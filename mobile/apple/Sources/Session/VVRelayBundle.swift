import CommonCrypto
import CryptoKit
import Foundation

struct VVRelayServerPin: Codable, Equatable {
    let name: String?
    let uri: String
    let server_pubkey_hex: String?
}

struct VVRelayBundlePayload: Codable, Equatable {
    let v: Int
    let mesh: String?
    let room: String?
    let secret: String?
    let peers: [String]
    let servers: [VVRelayServerPin]?
}

enum VVRelayBundleError: Error, Equatable {
    case invalidFormat
    case emptyPassphrase
    case unsupportedVersion
    case invalidServerPubkey
    case cryptoFailed
}

/// Cross-platform encrypted relay & mesh bundle codec (`vsp-relay://enc1/`).
/// Wire format matches Rust `vibe-quic-core::relay_bundle`, TypeScript `relayBundle.ts`,
/// and Android `RelayBundleCodec.java`.
enum VVRelayBundleCodec {
    static let prefix = "vsp-relay://enc1/"
    static let version = 1
    static let aad = Data("vsp-relay-bundle-enc1".utf8)
    static let pbkdf2Iterations: UInt32 = 210_000
    static let saltLen = 16
    static let nonceLen = 12
    static let tagLen = 16

    static func isValidServerPubkeyHex(_ value: String) -> Bool {
        let bytes = Array(value.utf8)
        guard bytes.count == 64 else { return false }
        return bytes.allSatisfy { b in
            (b >= 48 && b <= 57) || (b >= 97 && b <= 102)
        }
    }

    static func encode(_ payload: VVRelayBundlePayload, passphrase: String) throws -> String {
        guard !passphrase.isEmpty else { throw VVRelayBundleError.emptyPassphrase }
        guard payload.v == version else { throw VVRelayBundleError.unsupportedVersion }
        for pin in payload.servers ?? [] {
            if let key = pin.server_pubkey_hex, !isValidServerPubkeyHex(key) {
                throw VVRelayBundleError.invalidServerPubkey
            }
        }
        var salt = Data(count: saltLen)
        var nonce = Data(count: nonceLen)
        let s1 = salt.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, saltLen, $0.baseAddress!) }
        let s2 = nonce.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, nonceLen, $0.baseAddress!) }
        guard s1 == errSecSuccess, s2 == errSecSuccess else { throw VVRelayBundleError.cryptoFailed }
        return try encode(payload, passphrase: passphrase, salt: salt, nonce: nonce)
    }

    static func encode(
        _ payload: VVRelayBundlePayload,
        passphrase: String,
        salt: Data,
        nonce: Data
    ) throws -> String {
        guard !passphrase.isEmpty else { throw VVRelayBundleError.emptyPassphrase }
        guard payload.v == version else { throw VVRelayBundleError.unsupportedVersion }
        guard salt.count == saltLen, nonce.count == nonceLen else { throw VVRelayBundleError.invalidFormat }
        let plaintext = try JSONEncoder().encode(payload)
        let key = try deriveKey(passphrase: passphrase, salt: salt)
        let gcmNonce = try AES.GCM.Nonce(data: nonce)
        let sealed = try AES.GCM.seal(plaintext, using: key, nonce: gcmNonce, authenticating: aad)
        var wire = Data(capacity: saltLen + nonceLen + sealed.ciphertext.count + tagLen)
        wire.append(salt)
        wire.append(nonce)
        wire.append(sealed.ciphertext)
        wire.append(sealed.tag)
        return prefix + base64UrlEncode(wire)
    }

    static func decode(_ bundle: String, passphrase: String) throws -> VVRelayBundlePayload {
        guard bundle.hasPrefix(prefix) else { throw VVRelayBundleError.invalidFormat }
        guard !passphrase.isEmpty else { throw VVRelayBundleError.emptyPassphrase }
        let encoded = String(bundle.dropFirst(prefix.count))
        guard let wire = base64UrlDecode(encoded), wire.count >= saltLen + nonceLen + tagLen else {
            throw VVRelayBundleError.invalidFormat
        }
        let salt = wire.prefix(saltLen)
        let nonceData = wire.dropFirst(saltLen).prefix(nonceLen)
        let body = wire.dropFirst(saltLen + nonceLen)
        let ciphertext = body.dropLast(tagLen)
        let tag = body.suffix(tagLen)
        let key = try deriveKey(passphrase: passphrase, salt: salt)
        let plaintext: Data
        do {
            let box = try AES.GCM.SealedBox(
                nonce: try AES.GCM.Nonce(data: nonceData),
                ciphertext: ciphertext,
                tag: tag
            )
            plaintext = try AES.GCM.open(box, using: key, authenticating: aad)
        } catch {
            throw VVRelayBundleError.cryptoFailed
        }
        let payload: VVRelayBundlePayload
        do {
            payload = try JSONDecoder().decode(VVRelayBundlePayload.self, from: plaintext)
        } catch {
            throw VVRelayBundleError.invalidFormat
        }
        guard payload.v == version else { throw VVRelayBundleError.unsupportedVersion }
        for pin in payload.servers ?? [] {
            if let keyHex = pin.server_pubkey_hex, !isValidServerPubkeyHex(keyHex) {
                throw VVRelayBundleError.invalidServerPubkey
            }
        }
        return payload
    }

    private static func deriveKey(passphrase: String, salt: Data) throws -> SymmetricKey {
        let passBytes = Array(passphrase.utf8)
        var derived = [UInt8](repeating: 0, count: 32)
        let status = salt.withUnsafeBytes { saltBuf in
            passBytes.withUnsafeBytes { passBuf in
                CCKeyDerivationPBKDF(
                    CCPBKDFAlgorithm(kCCPBKDF2),
                    passBuf.baseAddress?.assumingMemoryBound(to: Int8.self),
                    passBytes.count,
                    saltBuf.baseAddress?.assumingMemoryBound(to: UInt8.self),
                    salt.count,
                    CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA256),
                    pbkdf2Iterations,
                    &derived,
                    derived.count
                )
            }
        }
        guard status == kCCSuccess else { throw VVRelayBundleError.cryptoFailed }
        return SymmetricKey(data: derived)
    }

    private static func base64UrlEncode(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    private static func base64UrlDecode(_ input: String) -> Data? {
        var std = input
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        let rem = std.count % 4
        if rem == 1 { return nil }
        if rem > 0 { std.append(String(repeating: "=", count: 4 - rem)) }
        return Data(base64Encoded: std)
    }
}
