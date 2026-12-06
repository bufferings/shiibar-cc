#!/usr/bin/env swift
// Removes other apps' icons from the menu bar strip of a cropped screenshot
// (docs/DEVELOPMENT.md, README screenshots).
//
//   swift scripts/screenshot/fillbar.swift <in.png> <out.png> <height> <x0:x1>...
//
// For each pixel column range [x0, x1) and each row in [0, height), the
// pixels are replaced by a linear blend of the two pixels just outside the
// range on that row. The menu bar is translucent over the wallpaper, so a
// flat fill or a copied patch leaves a visible band; blending per row keeps
// the gradient. All values are in pixels of the image. Each range must lie
// strictly inside the image (0 < x0 < x1 < width), so that both outside
// pixels exist, and the height must be positive.
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
guard args.count >= 5, let height = Int(args[3]), height > 0 else {
    FileHandle.standardError.write("usage: fillbar.swift <in.png> <out.png> <height> <x0:x1>...\n".data(using: .utf8)!)
    exit(2)
}
guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: args[1]) as CFURL, nil),
      let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
    FileHandle.standardError.write("cannot read \(args[1])\n".data(using: .utf8)!)
    exit(1)
}
let width = image.width, imageHeight = image.height
// The bitmap below is 8-bit RGBA, so only an RGB color space fits it.
let rgbColorSpace = image.colorSpace.flatMap { $0.model == .rgb ? $0 : nil }
    ?? CGColorSpace(name: CGColorSpace.sRGB)!
// The context allocates and owns the pixel buffer (data: nil), so the buffer
// stays valid for as long as the context lives. A pointer made from a Swift
// array with `&array` is only valid during the call that receives it.
guard let context = CGContext(
    data: nil, width: width, height: imageHeight, bitsPerComponent: 8, bytesPerRow: width * 4,
    // Keep the capture's own color space (Display P3 on many Macs) so the
    // repainted strip matches the rest of the image.
    space: rgbColorSpace, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
      let data = context.data else {
    FileHandle.standardError.write("cannot create a \(width)x\(imageHeight) bitmap\n".data(using: .utf8)!)
    exit(1)
}
context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: imageHeight))
let bytesPerRow = context.bytesPerRow
let pixels = data.bindMemory(to: UInt8.self, capacity: bytesPerRow * imageHeight)

for range in args[4...] {
    let bounds = range.split(separator: ":").compactMap { Int($0) }
    guard bounds.count == 2, bounds[0] > 0, bounds[0] < bounds[1], bounds[1] < width else {
        FileHandle.standardError.write("bad range \(range) (need 0 < x0 < x1 < \(width))\n".data(using: .utf8)!)
        exit(2)
    }
    let x0 = bounds[0], x1 = bounds[1]
    for y in 0..<min(height, imageHeight) {
        let row = y * bytesPerRow
        let left = row + (x0 - 1) * 4, right = row + x1 * 4
        for x in x0..<x1 {
            let t = Double(x - x0 + 1) / Double(x1 - x0 + 1)
            for channel in 0..<4 {
                let blended = Double(pixels[left + channel]) * (1 - t) + Double(pixels[right + channel]) * t
                pixels[row + x * 4 + channel] = UInt8(blended.rounded())
            }
        }
    }
}

let output = context.makeImage()!
let destination = CGImageDestinationCreateWithURL(
    URL(fileURLWithPath: args[2]) as CFURL, UTType.png.identifier as CFString, 1, nil)!
CGImageDestinationAddImage(destination, output, nil)
guard CGImageDestinationFinalize(destination) else {
    FileHandle.standardError.write("cannot write \(args[2])\n".data(using: .utf8)!)
    exit(1)
}
