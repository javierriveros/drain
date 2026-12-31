// Renders assets/*.svg into the files the app ships. Run: swift scripts/icons.swift
import AppKit

func render(_ svg: String, _ width: Int, _ height: Int, to path: String) throws {
  func draw(_ image: NSImage, _ w: Int, _ h: Int) -> NSBitmapImageRep {
    let rep = NSBitmapImageRep(
      bitmapDataPlanes: nil, pixelsWide: w, pixelsHigh: h, bitsPerSample: 8, samplesPerPixel: 4,
      hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSGraphicsContext.current!.imageInterpolation = .high
    image.draw(in: NSRect(x: 0, y: 0, width: w, height: h))
    return rep
  }
  // SVG masks are drawn without smoothing, so draw large first and scale down.
  let large = NSImage(size: NSSize(width: width, height: height))
  large.addRepresentation(draw(NSImage(contentsOfFile: svg)!, width * 8, height * 8))
  let png = draw(large, width, height).representation(using: .png, properties: [:])!
  try png.write(to: URL(fileURLWithPath: path))
}

let iconset = NSTemporaryDirectory() + "Drain.iconset"
try? FileManager.default.removeItem(atPath: iconset)
try FileManager.default.createDirectory(atPath: iconset, withIntermediateDirectories: true)
for size in [16, 32, 128, 256, 512] {
  try render("assets/icon.svg", size, size, to: "\(iconset)/icon_\(size)x\(size).png")
  try render("assets/icon.svg", size * 2, size * 2, to: "\(iconset)/icon_\(size)x\(size)@2x.png")
}
let iconutil = Process()
iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
iconutil.arguments = ["-c", "icns", iconset, "-o", "assets/Drain.icns"]
try iconutil.run()
iconutil.waitUntilExit()
try render("assets/menubar.svg", 24, 36, to: "assets/menubar.png")
