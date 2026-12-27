import CoreGraphics
import QuartzCore
import UIKit

struct VVCursorCachedShape {
    let hash: UInt64
    let width: Int
    let height: Int
    let premultipliedRGBA: Data
    let image: CGImage
}

final class VVCursorShapeCache {
    static let maxEntries = 32
    private var entries: [VVCursorCachedShape] = []

    static func premultiplyStraightRGBA(_ src: UnsafeBufferPointer<UInt8>, width: Int, height: Int) -> Data {
        guard (1...256).contains(width), (1...256).contains(height),
              src.count == width * height * 4 else { return Data() }
        let count = src.count
        var out = Data(count: count)
        out.withUnsafeMutableBytes { dstRaw in
            guard let dst = dstRaw.bindMemory(to: UInt8.self).baseAddress else { return }
            var i = 0
            while i + 3 < count {
                let a = UInt32(src[i + 3])
                if a == 0 {
                    dst[i] = 0
                    dst[i + 1] = 0
                    dst[i + 2] = 0
                    dst[i + 3] = 0
                } else if a == 255 {
                    dst[i] = src[i]
                    dst[i + 1] = src[i + 1]
                    dst[i + 2] = src[i + 2]
                    dst[i + 3] = 255
                } else {
                    dst[i] = UInt8((UInt32(src[i]) * a + 127) / 255)
                    dst[i + 1] = UInt8((UInt32(src[i + 1]) * a + 127) / 255)
                    dst[i + 2] = UInt8((UInt32(src[i + 2]) * a + 127) / 255)
                    dst[i + 3] = UInt8(a)
                }
                i += 4
            }
        }
        return out
    }

    func record(hash: UInt64, width: Int, height: Int, straightRGBA: UnsafeBufferPointer<UInt8>) -> VVCursorCachedShape? {
        guard width > 0, height > 0, width <= 256, height <= 256,
              straightRGBA.count == width * height * 4 else { return nil }
        let premul = Self.premultiplyStraightRGBA(straightRGBA, width: width, height: height)
        let info = CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
              let provider = CGDataProvider(data: premul as CFData),
              let image = CGImage(width: width, height: height, bitsPerComponent: 8,
                                  bitsPerPixel: 32, bytesPerRow: width * 4, space: space,
                                  bitmapInfo: CGBitmapInfo(rawValue: info), provider: provider,
                                  decode: nil, shouldInterpolate: true, intent: .defaultIntent)
        else { return nil }
        let shape = VVCursorCachedShape(hash: hash, width: width, height: height,
                                        premultipliedRGBA: premul, image: image)
        if hash != 0 {
            entries.removeAll { $0.hash == hash }
            if entries.count >= Self.maxEntries { entries.removeFirst() }
            entries.append(shape)
        }
        return shape
    }

    func lookup(hash: UInt64, width: Int, height: Int) -> VVCursorCachedShape? {
        guard hash != 0, let idx = entries.firstIndex(where: {
            $0.hash == hash && (width <= 0 || $0.width == width) && (height <= 0 || $0.height == height)
        }) else { return nil }
        let hit = entries.remove(at: idx)
        entries.append(hit)
        return hit
    }
}

/// Cursor packets are drained by VVPlayback. Moving the pointer only repositions
/// a small layer; no display-link poll or full-screen bitmap draw is necessary.
final class VVCursorOverlayView: UIView {
    private let glyph = CALayer()
    private var update: VVCursorUpdate?
    private var pointer = CGPoint(x: 0.5, y: 0.5)
    private var viewportRect = CGRect.zero
    private var remoteFrameSize = CGSize.zero
    private var active = false
    private var cachedKind: Int32?
    private var cachedSize = CGSize.zero
    private var cachedScale: CGFloat = 0

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        isOpaque = false
        backgroundColor = .clear
        clipsToBounds = true
        glyph.isHidden = true
        glyph.minificationFilter = .trilinear
        glyph.magnificationFilter = .linear
        layer.addSublayer(glyph)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    func updateLayout(viewport: CGRect, frameSize: CGSize, active: Bool) {
        guard viewport != viewportRect || frameSize != remoteFrameSize || self.active != active else { return }
        viewportRect = viewport
        remoteFrameSize = frameSize
        self.active = active
        refresh()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        refresh()
    }

    func setPointer(_ point: CGPoint) {
        guard pointer != point else { return }
        pointer = point
        if update?.normalizedX == nil || update?.normalizedY == nil { refresh() }
    }

    func apply(_ cursor: VVCursorUpdate?) {
        update = cursor
        refresh()
    }

    private func refresh() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        guard active, let update, update.visible, update.kind != 10,
              !viewportRect.isEmpty, remoteFrameSize.width > 0, remoteFrameSize.height > 0
        else {
            glyph.isHidden = true
            return
        }
        let scale = max(1, window?.screen.scale ?? traitCollection.displayScale)
        let nx = min(1, max(0, update.normalizedX ?? pointer.x))
        let ny = min(1, max(0, update.normalizedY ?? pointer.y))
        let x = viewportRect.minX + nx * max(0, viewportRect.width - 1 / scale)
        let y = viewportRect.minY + ny * max(0, viewportRect.height - 1 / scale)
        let zoom = min(viewportRect.width / remoteFrameSize.width, viewportRect.height / remoteFrameSize.height)
        let size: CGSize
        let anchor: CGPoint
        if update.kind == 11, let image = update.image {
            let width = CGFloat(image.width)
            let height = CGFloat(image.height)
            size = CGSize(width: max(1, min(512, round(width * zoom * scale))) / scale,
                          height: max(1, min(512, round(height * zoom * scale))) / scale)
            anchor = CGPoint(x: min(1, max(0, update.hotX / width)), y: min(1, max(0, update.hotY / height)))
            glyph.contents = image
            cachedKind = nil
        } else {
            let kind = update.kind
            let side = min(128, max(24, round(update.width * zoom * scale) / scale))
            size = CGSize(width: side, height: side)
            switch kind {
            case 2, 4...9: anchor = CGPoint(x: 0.5, y: 0.5)
            case 3: anchor = CGPoint(x: 0.375, y: 0.125)
            default: anchor = CGPoint(x: 0.125, y: 0.125)
            }
            if cachedKind != kind || cachedSize != size || cachedScale != scale {
                let format = UIGraphicsImageRendererFormat()
                format.scale = scale
                format.preferredRange = .standard
                let image = UIGraphicsImageRenderer(size: size, format: format).image { output in
                    self.drawVectorGlyph(in: output.cgContext, kind: kind, x: anchor.x * side,
                                    y: anchor.y * side, basePts: side / 32)
                }
                glyph.contents = image.cgImage
                cachedKind = kind
                cachedSize = size
                cachedScale = scale
            }
        }
        glyph.contentsScale = scale
        glyph.frame = CGRect(x: round((x - anchor.x * size.width) * scale) / scale,
                             y: round((y - anchor.y * size.height) * scale) / scale,
                             width: size.width, height: size.height)
        glyph.isHidden = false
    }

    private func drawVectorGlyph(in ctx: CGContext, kind: Int32, x: CGFloat, y: CGFloat, basePts: CGFloat) {
        let ink = UIColor(red: 12.0 / 255.0, green: 23.0 / 255.0, blue: 34.0 / 255.0, alpha: 1.0).cgColor
        let white = UIColor.white.cgColor

        switch kind {
        case 2, 4:
            let span = (kind == 2 ? 10.0 : 11.0) * basePts
            let cap = 4.0 * basePts
            let path = CGMutablePath()
            path.move(to: CGPoint(x: x, y: y - span))
            path.addLine(to: CGPoint(x: x, y: y + span))
            if kind == 2 {
                path.move(to: CGPoint(x: x - cap, y: y - span))
                path.addLine(to: CGPoint(x: x + cap, y: y - span))
                path.move(to: CGPoint(x: x - cap, y: y + span))
                path.addLine(to: CGPoint(x: x + cap, y: y + span))
            } else {
                path.move(to: CGPoint(x: x - span, y: y))
                path.addLine(to: CGPoint(x: x + span, y: y))
            }
            ctx.setLineCap(.square)
            ctx.addPath(path)
            ctx.setStrokeColor(white)
            ctx.setLineWidth(2.6 * basePts)
            ctx.strokePath()
            ctx.addPath(path)
            ctx.setStrokeColor(ink)
            ctx.setLineWidth(1.2 * basePts)
            ctx.strokePath()
        case 3:
            let path = CGMutablePath()
            ctx.translateBy(x: x, y: y)
            ctx.scaleBy(x: basePts, y: basePts)
            path.move(to: CGPoint(x: -2, y: 12))
            path.addLine(to: CGPoint(x: -2, y: 2))
            path.addCurve(to: CGPoint(x: 2, y: 2), control1: CGPoint(x: -2, y: -1), control2: CGPoint(x: 2, y: -1))
            path.addLine(to: CGPoint(x: 2, y: 8))
            for i in 0..<3 {
                let offset = CGFloat(2 + i * 4)
                let top = CGFloat(8 + i)
                path.addQuadCurve(to: CGPoint(x: offset + 4, y: top + 1), control: CGPoint(x: offset + 2, y: top - 2))
            }
            path.addLine(to: CGPoint(x: 14, y: 18))
            path.addLine(to: CGPoint(x: 12, y: 24))
            path.addLine(to: CGPoint(x: 1, y: 24))
            path.addLine(to: CGPoint(x: -8, y: 13))
            path.addQuadCurve(to: CGPoint(x: -2, y: 14), control: CGPoint(x: -9, y: 8))
            path.closeSubpath()
            ctx.setLineJoin(.round)
            ctx.setLineWidth(1.5)
            ctx.setStrokeColor(ink)
            ctx.setFillColor(white)
            ctx.addPath(path)
            ctx.drawPath(using: .fillStroke)
        case 5, 6, 7, 8:
            let angle: CGFloat = switch kind {
            case 6: .pi / 2
            case 7: .pi / 4
            case 8: -.pi / 4
            default: 0
            }
            ctx.saveGState()
            ctx.translateBy(x: x, y: y)
            ctx.rotate(by: angle)
            let s = basePts
            let p = CGMutablePath()
            p.move(to: CGPoint(x: -12 * s, y: 0))
            p.addLine(to: CGPoint(x: -5.5 * s, y: -5.5 * s))
            p.addLine(to: CGPoint(x: -5.5 * s, y: -1.8 * s))
            p.addLine(to: CGPoint(x: 5.5 * s, y: -1.8 * s))
            p.addLine(to: CGPoint(x: 5.5 * s, y: -5.5 * s))
            p.addLine(to: CGPoint(x: 12 * s, y: 0))
            p.addLine(to: CGPoint(x: 5.5 * s, y: 5.5 * s))
            p.addLine(to: CGPoint(x: 5.5 * s, y: 1.8 * s))
            p.addLine(to: CGPoint(x: -5.5 * s, y: 1.8 * s))
            p.addLine(to: CGPoint(x: -5.5 * s, y: 5.5 * s))
            p.closeSubpath()
            ctx.addPath(p)
            ctx.setLineJoin(.round)
            ctx.setStrokeColor(white)
            ctx.setLineWidth(2.4 * s)
            ctx.strokePath()
            ctx.addPath(p)
            ctx.setFillColor(ink)
            ctx.fillPath()
            ctx.restoreGState()
        case 9:
            let r = 8.0 * basePts
            let circle = CGRect(x: x - r, y: y - r, width: r * 2, height: r * 2)
            ctx.setStrokeColor(white)
            ctx.setLineWidth(5.0 * basePts)
            ctx.strokeEllipse(in: circle)
            ctx.setStrokeColor(UIColor(red: 17.0 / 255.0, green: 90.0 / 255.0, blue: 175.0 / 255.0, alpha: 1.0).cgColor)
            ctx.setLineWidth(3.0 * basePts)
            ctx.strokeEllipse(in: circle)
        default:
            let s = basePts
            let p = CGMutablePath()
            p.move(to: CGPoint(x: x, y: y))
            p.addLine(to: CGPoint(x: x + 15.2 * s, y: y + 12.4 * s))
            p.addLine(to: CGPoint(x: x + 9.0 * s, y: y + 12.4 * s))
            p.addLine(to: CGPoint(x: x + 12.2 * s, y: y + 19.8 * s))
            p.addLine(to: CGPoint(x: x + 8.3 * s, y: y + 21.5 * s))
            p.addLine(to: CGPoint(x: x + 5.1 * s, y: y + 14.1 * s))
            p.addLine(to: CGPoint(x: x, y: y + 18.6 * s))
            p.closeSubpath()
            ctx.addPath(p)
            ctx.setFillColor(white)
            ctx.fillPath()
            ctx.addPath(p)
            ctx.setLineJoin(.round)
            ctx.setStrokeColor(ink)
            ctx.setLineWidth(1.35 * s)
            ctx.strokePath()
        }
    }
}
