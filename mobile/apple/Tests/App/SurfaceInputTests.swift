import UIKit
import XCTest
@testable import VVRemote

final class SurfaceInputTests: XCTestCase {
    private let a = ObjectIdentifier(Int.self)
    private let b = ObjectIdentifier(String.self)
    private let frame = CGSize(width: 1600, height: 900)
    private let bounds = CGRect(x: 0, y: 0, width: 1000, height: 750)

    func testPinchTracksMovingMidpointAndSavesOnlyOnLastFingerUp() throws {
        var editor = VVViewportEditor()
        func send(_ phase: VVSurfacePhase, _ changes: [ObjectIdentifier: CGPoint]) -> VVViewport? {
            editor.handle(phase, changes: changes, frame: frame, bounds: bounds, stretch: false)
        }
        let initial = editor.state.rect(frame: frame, bounds: bounds, stretch: false)
        let original = try XCTUnwrap(InputMapping.project(CGPoint(x: 350, y: 300), in: initial, held: false))
        XCTAssertNil(send(.down, [a: CGPoint(x: 250, y: 300), b: CGPoint(x: 450, y: 300)]))
        XCTAssertNil(send(.move, [a: CGPoint(x: 200, y: 320), b: CGPoint(x: 600, y: 320)]))
        XCTAssertEqual(editor.state.zoom, 2)
        let magnified = editor.state.rect(frame: frame, bounds: bounds, stretch: false)
        let point = try XCTUnwrap(InputMapping.project(CGPoint(x: 400, y: 320), in: magnified, held: false))
        XCTAssertEqual(point.x, original.x, accuracy: 1e-6)
        XCTAssertEqual(point.y, original.y, accuracy: 1e-6)
        XCTAssertNil(send(.up, [a: CGPoint(x: 200, y: 320)]))
        XCTAssertNil(send(.move, [b: CGPoint(x: 620, y: 345)]))
        XCTAssertEqual(editor.saved, VVViewport())
        let final = try XCTUnwrap(send(.up, [b: CGPoint(x: 620, y: 345)]))
        XCTAssertEqual(editor.saved, final)
        let panned = final.rect(frame: frame, bounds: bounds, stretch: false)
        XCTAssertEqual(panned.minX, magnified.minX + 20, accuracy: 1e-6)
        XCTAssertEqual(panned.minY, magnified.minY + 25, accuracy: 1e-6)
        XCTAssertNil(send(.up, [b: .zero]))
    }

    func testPanClampsToImageAndCancellationRestoresSavedViewport() {
        var editor = VVViewportEditor()
        let saved = VVViewport(zoom: 2)
        editor.load(saved)
        XCTAssertNil(editor.handle(.down, changes: [a: .zero], frame: frame, bounds: bounds, stretch: true))
        XCTAssertNil(editor.handle(.move, changes: [a: CGPoint(x: 1000, y: 750)],
                                   frame: frame, bounds: bounds, stretch: true))
        XCTAssertEqual(editor.state.center, CGPoint(x: 0.25, y: 0.25))
        XCTAssertEqual(editor.state.rect(frame: frame, bounds: bounds, stretch: true).origin, .zero)
        XCTAssertNil(editor.handle(.cancel, changes: [a: .zero], frame: frame, bounds: bounds, stretch: true))
        XCTAssertEqual(editor.state, saved)
        XCTAssertNil(editor.handle(.up, changes: [a: .zero], frame: frame, bounds: bounds, stretch: true))
    }

    func testPinchLimitsAndNoOpPanAtOriginalSize() {
        var editor = VVViewportEditor()
        func send(_ phase: VVSurfacePhase, _ span: CGFloat) -> VVViewport? {
            editor.handle(phase, changes: [a: CGPoint(x: 500 - span / 2, y: 375),
                                            b: CGPoint(x: 500 + span / 2, y: 375)],
                          frame: frame, bounds: bounds, stretch: false)
        }
        XCTAssertNil(send(.down, 50))
        XCTAssertNil(send(.move, 850))
        XCTAssertEqual(editor.state.zoom, 8)
        XCTAssertNil(send(.move, 20))
        XCTAssertEqual(editor.state, VVViewport())
        XCTAssertNil(send(.up, 20))
        XCTAssertNil(editor.handle(.down, changes: [a: .zero], frame: frame, bounds: bounds, stretch: false))
        XCTAssertNil(editor.handle(.up, changes: [a: CGPoint(x: 55, y: 120)],
                                   frame: frame, bounds: bounds, stretch: false))
    }

    func testQuickSwipeAndAdditionalContactKeepNativeTouch() {
        var drag = VVFingerDrag()
        let moved = CGPoint(x: 12, y: 0)
        drag.arm(id: 0, at: .zero, time: 1)
        XCTAssertEqual(drag.sample(id: 0, phase: .move, at: moved, time: 1.2), .nativeTouch)
        XCTAssertEqual(drag.sample(id: 0, phase: .move, at: moved, time: 1.5), .nativeTouch)
        drag.arm(id: 0, at: .zero, time: 2)
        XCTAssertNil(drag.interrupt())
        XCTAssertEqual(drag.sample(id: 0, phase: .move, at: moved, time: 2.6), .nativeTouch)
        drag.arm(id: 0, at: .zero, time: 3)
        XCTAssertEqual(drag.sample(id: 0, phase: .up, at: .zero, time: 3.8), .nativeTouch)
        XCTAssertFalse(drag.dragging)
    }

    func testLongHoldPromotesAtOriginalPointThenReleasesExactlyOnce() {
        let down = CGPoint(x: 30, y: 40)
        let moved = CGPoint(x: 60, y: 70)
        for end in [VVSurfacePhase.up, .cancel] {
            var drag = VVFingerDrag()
            drag.arm(id: 5, at: down, time: 1)
            XCTAssertEqual(drag.sample(id: 5, phase: .move, at: CGPoint(x: 34, y: 41), time: 1.1), .nativeTouch)
            XCTAssertEqual(drag.sample(id: 5, phase: .move, at: moved, time: 1.25), .promote(down))
            XCTAssertTrue(drag.dragging)
            XCTAssertEqual(drag.sample(id: 5, phase: .move, at: moved, time: 1.3), .move)
            XCTAssertEqual(drag.sample(id: 5, phase: end, at: moved, time: 1.5), .release)
            XCTAssertFalse(drag.dragging)
            XCTAssertNil(drag.interrupt())
        }
    }

    func testTrackpadPressSurvivesEmptyMovementMaskAndReleaseOutsideLetterbox() {
        let rect = VVViewport().rect(frame: frame, bounds: bounds, stretch: false)
        var press = VVPointerPress()
        XCTAssertNil(press.handle(.down, id: a, mask: 1, at: .zero, in: rect))
        XCTAssertNil(press.handle(.move, id: a, mask: 1, at: CGPoint(x: 200, y: 200), in: rect))
        XCTAssertEqual(press.buttons, 0)
        XCTAssertEqual(press.handle(.down, id: a, mask: 0, at: CGPoint(x: 500, y: 375), in: rect),
                       CGPoint(x: 0.5, y: 0.5))
        XCTAssertEqual(press.buttons, 1)
        XCTAssertNotNil(press.handle(.move, id: a, mask: 0, at: CGPoint(x: 600, y: 400), in: rect))
        XCTAssertNil(press.handle(.up, id: b, mask: 0, at: .zero, in: rect))
        XCTAssertEqual(press.buttons, 1)
        XCTAssertEqual(press.handle(.up, id: a, mask: 1, at: CGPoint(x: 1200, y: 30), in: rect),
                       CGPoint(x: 1, y: 0))
        XCTAssertEqual(press.buttons, 0)
    }

    func testTrackpadCancelReleasesLastPositionInZoomedViewport() {
        let rect = VVViewport(zoom: 2, center: CGPoint(x: 0.25, y: 0.75))
            .rect(frame: frame, bounds: bounds, stretch: true)
        var press = VVPointerPress()
        let center = CGPoint(x: 500, y: 375)
        let expected = CGPoint(x: 0.25, y: 0.75)
        XCTAssertEqual(press.handle(.down, id: a, mask: 2, at: center, in: rect), expected)
        XCTAssertEqual(press.buttons, 2)
        XCTAssertEqual(press.handle(.cancel, id: a, mask: 0, at: .zero, in: rect), expected)
        XCTAssertEqual(press.buttons, 0)
        XCTAssertNil(press.handle(.up, id: a, mask: 0, at: .zero, in: rect))
    }

    @MainActor
    func testRendererAndInputShareViewportAndEditModeDisablesRemoteInput() async {
        let video = UIView()
        let surface = InputView(session: VVSession(), video: video)
        surface.frame = bounds
        let state = VVViewport(zoom: 2, center: CGPoint(x: 0.375, y: 0.5))
        surface.configure(frame: frame, active: true, viewportState: state, editingViewport: true)
        surface.layoutIfNeeded()
        XCTAssertFalse(surface.canBecomeFirstResponder)
        XCTAssertTrue(surface.clipsToBounds)
        let content = InputMapping.viewport(frame: frame, in: video.bounds)
        XCTAssertEqual(video.convert(content, to: surface), state.rect(frame: frame, bounds: bounds, stretch: false))
        surface.configure(frame: frame, active: true)
        surface.layoutIfNeeded()
        XCTAssertTrue(surface.canBecomeFirstResponder)
        XCTAssertTrue(video.transform.isIdentity)
    }

    @MainActor
    func testHostCursorModeDiscardsCachedAndLateLocalCursorPackets() async throws {
        let session = VVSession()
        let surface = InputView(session: session, video: UIView())
        surface.frame = bounds
        surface.configure(frame: frame, active: true)
        surface.layoutIfNeeded()
        let overlay = try XCTUnwrap(surface.subviews.compactMap { $0 as? VVCursorOverlayView }.first)
        let glyph = try XCTUnwrap(overlay.layer.sublayers?.first)
        let cursor = VVCursorUpdate(kind: 1, visible: true, normalizedX: 0.5, normalizedY: 0.5,
                                    hotX: 0, hotY: 0, width: 32, height: 32, shapeHash: 0, image: nil)
        session.onCursor?(cursor)
        XCTAssertFalse(glyph.isHidden)
        surface.configure(frame: frame, active: false, localCursor: false)
        session.onCursor?(cursor)
        surface.configure(frame: frame, active: true, localCursor: false)
        XCTAssertTrue(glyph.isHidden)
        surface.configure(frame: frame, active: true, localCursor: true)
        XCTAssertTrue(glyph.isHidden)
        session.onCursor?(cursor)
        XCTAssertFalse(glyph.isHidden)
    }
}
