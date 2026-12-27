import UIKit
import XCTest
@testable import VVRemote

final class FloatingMouseTests: XCTestCase {
    private typealias Mouse = VVVirtualMouseGesture
    private let a = ObjectIdentifier(Int.self)
    private let b = ObjectIdentifier(String.self)
    private let origin = CGPoint(x: 40, y: 100)

    func testLeftAndRightDragKeepIndependentHIDMasks() {
        for key in [Mouse.Key.left, .right] {
            let mask: UInt32 = key == .left ? 1 : 2
            var mouse = Mouse()
            XCTAssertEqual(mouse.begin(key, id: a, at: origin), [.init(buttons: mask)])
            XCTAssertEqual(mouse.update(.move, id: a, at: CGPoint(x: 53, y: 129)),
                           [.init(delta: CGPoint(x: 13, y: 29), buttons: mask)])
            XCTAssertTrue(mouse.update(.up, id: b, at: origin).isEmpty)
            XCTAssertEqual(mouse.update(.up, id: a, at: CGPoint(x: 55, y: 130)),
                           [.init(delta: CGPoint(x: 2, y: 1), buttons: mask), .init()])
            XCTAssertNil(mouse.owner)
            XCTAssertTrue(mouse.cancel().isEmpty)
        }
    }

    func testCancelReleasesOnlyHeldButtonAndIgnoresLateEvents() {
        for key in Mouse.Key.allCases {
            var mouse = Mouse()
            _ = mouse.begin(key, id: a, at: origin)
            let expected: [Mouse.Event] = key == .left || key == .right ? [.init()] : []
            XCTAssertEqual(mouse.update(.cancel, id: a, at: origin), expected)
            XCTAssertTrue(mouse.update(.up, id: a, at: origin).isEmpty)
            XCTAssertTrue(mouse.cancel().isEmpty)
            XCTAssertNil(mouse.key)
        }
    }

    func testMiddleTapAndWheelDoNotTriggerEachOther() {
        var mouse = Mouse()
        XCTAssertTrue(mouse.begin(.middle, id: a, at: origin).isEmpty)
        XCTAssertEqual(mouse.update(.up, id: a, at: CGPoint(x: 42, y: 100)), [.init(buttons: 4), .init()])
        _ = mouse.begin(.middle, id: a, at: origin)
        XCTAssertTrue(mouse.update(.move, id: a, at: CGPoint(x: 40, y: 90)).isEmpty)
        XCTAssertEqual(mouse.update(.move, id: a, at: CGPoint(x: 40, y: 28)), [.init(wheel: 480)])
        XCTAssertEqual(mouse.update(.move, id: a, at: origin), [.init(wheel: -480)])
        XCTAssertTrue(mouse.update(.up, id: a, at: origin).isEmpty)
    }

    func testMoveUsesVisibleBoundsInsideZoomedViewport() {
        var mouse = Mouse()
        XCTAssertTrue(mouse.begin(.move, id: a, at: origin).isEmpty)
        XCTAssertEqual(mouse.update(.move, id: a, at: CGPoint(x: 80, y: 100)),
                       [.init(delta: CGPoint(x: 40, y: 0))])
        let viewport = CGRect(x: -500, y: -400, width: 2000, height: 1600)
        let bounds = CGRect(x: 0, y: 0, width: 1000, height: 800)
        let result = Mouse.position(from: CGPoint(x: 0.5, y: 0.5), delta: CGPoint(x: 700, y: -800),
                                    viewport: viewport, bounds: bounds)
        XCTAssertEqual(result, CGPoint(x: 0.75, y: 0.25))
        XCTAssertTrue(mouse.cancel().isEmpty)
    }

    @MainActor
    func testVirtualControlsAreOptInPassiveAndDisappearWithInput() async throws {
        let view = InputView(session: VVSession(), video: UIView())
        let size = CGSize(width: 1024, height: 768)
        view.frame = CGRect(origin: .zero, size: size)
        view.configure(frame: size, active: true)
        view.layoutIfNeeded()
        func strip() -> VVFloatingMouse? { view.subviews.compactMap { $0 as? VVFloatingMouse }.first }
        XCTAssertNil(strip())
        view.configure(frame: size, active: true, trackpad: true, virtualMouse: true)
        let controls = try XCTUnwrap(strip())
        XCTAssertFalse(controls.isUserInteractionEnabled)
        XCTAssertNil(controls.key(at: .zero))
        XCTAssertTrue(view.bounds.contains(controls.frame))
        for key in Mouse.Key.allCases {
            let x = controls.frame.minX + controls.frame.width * (CGFloat(key.rawValue) + 0.5) / 4
            XCTAssertEqual(controls.key(at: CGPoint(x: x, y: controls.frame.midY)), key)
        }
        view.configure(frame: size, active: false, virtualMouse: true)
        XCTAssertNil(strip())
        view.configure(frame: size, active: true, editingViewport: true, virtualMouse: true)
        XCTAssertNil(strip())
        view.configure(frame: size, active: true, relativeMouse: true, virtualMouse: true)
        XCTAssertNil(strip())
        view.configure(frame: size, active: true, virtualMouse: true)
        XCTAssertNotNil(strip())
        view.configure(frame: size, active: true, virtualMouse: false)
        XCTAssertNil(strip())
    }
}
