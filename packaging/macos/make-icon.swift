// Builds Tir-icon-1024.png and Tir.icns from icon-source.png (a `tir snapshot` of scenes/caldera.tir).
// Usage: swiftc -O make-icon.swift -o /tmp/make-icon && /tmp/make-icon icon-source.png Tir-icon-1024.png
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let a = CommandLine.arguments
guard a.count == 3, let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: a[1]) as CFURL, nil),
      let img = CGImageSourceCreateImageAtIndex(src, 0, nil) else { fatalError("usage: make-icon in.png out.png") }
// Square crop that frames the caldera rim and slopes.
let crop = CGRect(x: 150, y: 270, width: 720, height: 720)
let cropped = img.cropping(to: crop)!
let n = 1024
let cs = CGColorSpace(name: CGColorSpace.sRGB)!
let ctx = CGContext(data: nil, width: n, height: n, bitsPerComponent: 8, bytesPerRow: 0, space: cs,
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
let body = CGRect(x: 100, y: 100, width: 824, height: 824)
let path = CGPath(roundedRect: body, cornerWidth: 185, cornerHeight: 185, transform: nil)
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: -12), blur: 24, color: CGColor(gray: 0, alpha: 0.4))
ctx.addPath(path); ctx.setFillColor(CGColor(gray: 0.2, alpha: 1)); ctx.fillPath()
ctx.restoreGState()
ctx.saveGState()
ctx.addPath(path); ctx.clip()
ctx.interpolationQuality = .high
ctx.draw(cropped, in: body)
// Soft inner edge so the tile reads against light backgrounds.
ctx.restoreGState()
ctx.addPath(path); ctx.setStrokeColor(CGColor(gray: 0, alpha: 0.25)); ctx.setLineWidth(2); ctx.strokePath()
let out = CGImageDestinationCreateWithURL(URL(fileURLWithPath: a[2]) as CFURL, UTType.png.identifier as CFString, 1, nil)!
CGImageDestinationAddImage(out, ctx.makeImage()!, nil)
CGImageDestinationFinalize(out)
