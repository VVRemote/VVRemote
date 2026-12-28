import Foundation
import Security

// Serializes read/modify/write across the library and any pairing or streaming sheets.
// Never hold this queue during a network call.
enum VVKeychain {
    static let devicesDidChangeNotification = Notification.Name("VVKeychainDevicesDidChange")
    private static let queue = DispatchQueue(label: "vv.ipad.credentials")
    private static let service = (Bundle.main.bundleIdentifier ?? "com.github.vvremote.app") + ".vsp"
    private static let identityAccount = "controller"
    private static let devicesAccount = "devices"
    private static let meshSecretAccount = "mesh.secret"

    private struct Identity: Codable {
        let uuid: String
        let pkcs8: String
    }

    private static func query(_ account: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account
        ]
    }

    private static func read<T: Decodable>(_ account: String, as: T.Type) throws -> T? {
        var search = query(account)
        search[kSecReturnData as String] = true
        search[kSecMatchLimit as String] = kSecMatchLimitOne
        var output: CFTypeRef?
        let result = SecItemCopyMatching(search as CFDictionary, &output)
        if result == errSecItemNotFound { return nil }
        guard result == errSecSuccess, let data = output as? Data,
              let decoded = try? JSONDecoder().decode(T.self, from: data)
        else { throw VVSessionError.keychain }
        return decoded
    }

    private static func save<T: Encodable>(_ value: T, account: String) throws {
        let item = query(account)
        let properties: [String: Any] = [
            kSecValueData as String: try JSONEncoder().encode(value),
            kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        ]
        var status = SecItemUpdate(item as CFDictionary, properties as CFDictionary)
        if status == errSecItemNotFound {
            let record = item.merging(properties) { _, new in new }
            status = SecItemAdd(record as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw VVSessionError.keychain }
    }

    // A fresh FFI handle per attempt permits prompt cancellation of an outstanding
    // wait: PIN without affecting another sheet or a paired session.
    static func openIdentity(allowCreation: Bool) throws -> (handle: UInt64, uuid: String) {
        try queue.sync {
            let stored = try read(identityAccount, as: Identity.self)
            guard stored != nil || allowCreation else { throw VVSessionError.keychain }
            var key: UnsafeMutablePointer<CChar>?
            let handle = vv_identity(stored?.pkcs8 ?? "", &key)
            defer { if let key { vv_free_string(key) } }
            guard handle > 0 else { throw VVSessionError.keychain }
            do {
                guard let key else { throw VVSessionError.keychain }
                let pkcs8 = String(cString: key)
                if let stored {
                    // Rust's generate_or_load falls back to a fresh key for invalid
                    // input. Reject that fallback to avoid losing an existing identity.
                    guard stored.pkcs8 == pkcs8 else { throw VVSessionError.keychain }
                    return (handle, stored.uuid)
                }
                let new = Identity(uuid: UUID().uuidString, pkcs8: pkcs8)
                try save(new, account: identityAccount)
                return (handle, new.uuid)
            } catch {
                vv_destroy_identity(handle)
                throw error
            }
        }
    }

    static func devices() throws -> [VVDevice] {
        try queue.sync { try read(devicesAccount, as: [VVDevice].self) ?? [] }
    }

    static func update(_ change: (inout [VVDevice]) -> Void) throws {
        let changed = try queue.sync { () -> Bool in
            var devices = try read(devicesAccount, as: [VVDevice].self) ?? []
            let previous = devices
            change(&devices)
            guard previous != devices else { return false }
            try save(devices, account: devicesAccount)
            VVFileGeneration.invalidateLostPeers(from: previous, to: devices)
            return true
        }
        if changed {
            DispatchQueue.main.async {
                NotificationCenter.default.post(name: devicesDidChangeNotification, object: nil)
            }
        }
    }

    static func meshSecret() throws -> String {
        (try queue.sync { try read(meshSecretAccount, as: String.self) }) ?? ""
    }

    static func setMeshSecret(_ secret: String) throws {
        try queue.sync { try save(secret, account: meshSecretAccount) }
    }
}
