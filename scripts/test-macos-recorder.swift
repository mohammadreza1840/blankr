// Small helper for scripts/test-macos-recorder.sh.
//
//   post <name> <value>                 sends the app a test command
//   frame <video> <seconds> <png>       saves one frame of a video
//   window <process id>                 prints where that program's largest window is,
//                                       as "x y width height" fractions of the screen
//   differ <png> <png> x y width height prints how much that part of two pictures
//                                       differs, from 0 (the same) to 255
import AVFoundation
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers

let arguments = Array(CommandLine.arguments.dropFirst())

func fail(_ message: String) -> Never {
    FileHandle.standardError.write("FAILED: \(message)\n".data(using: .utf8)!)
    exit(1)
}

func picture(_ path: String) -> CGImage {
    guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
          let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
    else { fail("can't read \(path)") }
    return image
}

/// Part of a picture, shrunk to a small grid of grays.
func grays(_ image: CGImage, _ part: [Double]) -> [UInt8] {
    let (w, h) = (Double(image.width), Double(image.height))
    let area = CGRect(x: part[0] * w, y: part[1] * h, width: part[2] * w, height: part[3] * h)
    guard let cut = image.cropping(to: area) else { fail("that part is outside the picture") }
    var pixels = [UInt8](repeating: 0, count: 64 * 64)
    pixels.withUnsafeMutableBytes { buffer in
        let context = CGContext(data: buffer.baseAddress, width: 64, height: 64, bitsPerComponent: 8, bytesPerRow: 64,
                                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)!
        context.draw(cut, in: CGRect(x: 0, y: 0, width: 64, height: 64))
    }
    return pixels
}

switch arguments.first {
case "post":
    DistributedNotificationCenter.default().postNotificationName(
        Notification.Name(arguments[1]), object: arguments[2], userInfo: nil, deliverImmediately: true)
    usleep(600_000)
case "frame":
    let generator = AVAssetImageGenerator(asset: AVURLAsset(url: URL(fileURLWithPath: arguments[1])))
    generator.requestedTimeToleranceBefore = .zero
    generator.requestedTimeToleranceAfter = .positiveInfinity
    let time = CMTime(seconds: Double(arguments[2])!, preferredTimescale: 600)
    guard let image = try? generator.copyCGImage(at: time, actualTime: nil),
          let output = CGImageDestinationCreateWithURL(
              URL(fileURLWithPath: arguments[3]) as CFURL, UTType.png.identifier as CFString, 1, nil)
    else { fail("no frame in \(arguments[1])") }
    CGImageDestinationAddImage(output, image, nil)
    if !CGImageDestinationFinalize(output) { fail("can't write \(arguments[3])") }
case "window":
    let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
    let screen = CGDisplayBounds(CGMainDisplayID())
    let ours = all.filter { ($0[kCGWindowOwnerPID as String] as? Int) == Int(arguments[1]) }
        .compactMap { ($0[kCGWindowBounds as String] as? NSDictionary).flatMap { CGRect(dictionaryRepresentation: $0) } }
    guard let window = ours.max(by: { $0.width * $0.height < $1.width * $1.height }), window.height > 100
    else { fail("that program shows no window") }
    let seen = window.intersection(screen)
    print(seen.minX / screen.width, seen.minY / screen.height, seen.width / screen.width, seen.height / screen.height)
case "differ":
    let part = arguments[3...6].map { Double($0)! }
    let (a, b) = (grays(picture(arguments[1]), part), grays(picture(arguments[2]), part))
    print(zip(a, b).reduce(0) { $0 + abs(Int($1.0) - Int($1.1)) } / a.count)
default:
    fail("unknown command")
}
