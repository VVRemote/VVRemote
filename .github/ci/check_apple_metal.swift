import Foundation
import Metal

@main
struct CheckAppleMetal {
    static func main() {
        guard MTLCreateSystemDefaultDevice() != nil else {
            print("The host has no Metal device. Simulator validation still applies.")
            return
        }
        do {
            _ = try VVDesktopPipelines()
            print("Desktop and patch pipelines compiled")
        } catch {
            print("Metal pipeline creation failed. \(error) \(error.localizedDescription)")
            exit(1)
        }
    }
}
