// Generates assets/AppIcon.icns for Flint from assets/flint_icon.svg.
// Usage: swift scripts/make_icon.swift
//
// Draws the elevated obsidian spark artwork with CoreGraphics at every iconset
// resolution inside the standard macOS padded rounded tile (824 × 824 at
// 100,100, corner radius 185) with a soft drop shadow, then packs the .icns
// with iconutil.

import AppKit

let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let assets = root.appendingPathComponent("assets")
let iconset = FileManager.default.temporaryDirectory
    .appendingPathComponent("Flint-\(ProcessInfo.processInfo.processIdentifier).iconset")

try? FileManager.default.removeItem(at: iconset)
try FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)

func rgb(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(
        red: CGFloat((hex >> 16) & 0xFF) / 255.0,
        green: CGFloat((hex >> 8) & 0xFF) / 255.0,
        blue: CGFloat(hex & 0xFF) / 255.0,
        alpha: alpha
    )
}

func makeGradient(_ colors: [CGColor], _ locations: [CGFloat]) -> CGGradient {
    CGGradient(
        colorsSpace: CGColorSpaceCreateDeviceRGB(),
        colors: colors as CFArray,
        locations: locations
    )!
}

/// Convert artwork coordinates (1024 × 1024, y-down) to CoreGraphics (y-up).
func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
    CGPoint(x: x, y: 1024.0 - y)
}

/// Tensioned 4-point spark silhouette with a hollow core (filled even-odd).
let sparkPath: CGPath = {
    let path = CGMutablePath()
    path.move(to: pt(512, 224))
    path.addCurve(to: pt(800, 512), control1: pt(538, 396), control2: pt(628, 486))
    path.addCurve(to: pt(512, 800), control1: pt(628, 538), control2: pt(538, 628))
    path.addCurve(to: pt(224, 512), control1: pt(486, 628), control2: pt(396, 538))
    path.addCurve(to: pt(512, 224), control1: pt(396, 486), control2: pt(486, 396))
    path.closeSubpath()

    path.move(to: pt(512, 388))
    path.addCurve(to: pt(388, 512), control1: pt(499, 462), control2: pt(462, 499))
    path.addCurve(to: pt(512, 636), control1: pt(462, 525), control2: pt(499, 562))
    path.addCurve(to: pt(636, 512), control1: pt(525, 562), control2: pt(562, 525))
    path.addCurve(to: pt(512, 388), control1: pt(562, 499), control2: pt(525, 462))
    path.closeSubpath()
    return path
}()

/// Top-left bevel highlight curve.
let bevelPath: CGPath = {
    let path = CGMutablePath()
    path.move(to: pt(224, 512))
    path.addCurve(to: pt(512, 224), control1: pt(396, 486), control2: pt(486, 396))
    path.addCurve(to: pt(800, 512), control1: pt(538, 396), control2: pt(628, 486))
    return path
}()

func drawIcon(pixelSize: Int) -> NSBitmapImageRep {
    let px = CGFloat(pixelSize)
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: pixelSize,
        pixelsHigh: pixelSize,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .deviceRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    )!
    rep.size = NSSize(width: px, height: px)

    NSGraphicsContext.saveGraphicsState()
    let context = NSGraphicsContext(bitmapImageRep: rep)!
    NSGraphicsContext.current = context
    let cg = context.cgContext
    cg.interpolationQuality = .high
    cg.setShouldAntialias(true)
    // Design canvas is 1024 × 1024 with a y-up coordinate system.
    cg.scaleBy(x: px / 1024.0, y: px / 1024.0)

    // macOS-style padded tile.
    let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
    let tilePath = CGPath(
        roundedRect: tile,
        cornerWidth: 185,
        cornerHeight: 185,
        transform: nil
    )

    // Soft drop shadow beneath the tile.
    cg.saveGState()
    cg.setShadow(
        offset: CGSize(width: 0, height: -10),
        blur: 24,
        color: CGColor(red: 0.10, green: 0.13, blue: 0.19, alpha: 0.24)
    )
    cg.addPath(tilePath)
    cg.setFillColor(rgb(0xDCE1EA))
    cg.fillPath()
    cg.restoreGState()

    // Artwork clipped to the rounded tile.
    cg.saveGState()
    cg.addPath(tilePath)
    cg.clip()

    // Studio porcelain / satin aluminum background.
    let bgCenter = pt(1024.0 * 0.42, 1024.0 * 0.22)
    let bgRadius = 1024.0 * 0.82
    let bgGradient = makeGradient(
        [rgb(0xFFFFFF), rgb(0xF1F3F7), rgb(0xDCE1EA)],
        [0.0, 0.52, 1.0]
    )
    cg.drawRadialGradient(
        bgGradient,
        startCenter: bgCenter,
        startRadius: 0,
        endCenter: bgCenter,
        endRadius: bgRadius,
        options: [.drawsBeforeStartLocation, .drawsAfterEndLocation]
    )

    // Four machined facet planes clipped to the tensioned spark.
    cg.saveGState()
    cg.addPath(sparkPath)
    cg.clip(using: .evenOdd)

    let facets: [(rect: CGRect, start: CGPoint, end: CGPoint, colors: [CGColor])] = [
        (
            CGRect(x: 200, y: 512, width: 312, height: 312),
            pt(224, 224), pt(512, 512),
            [rgb(0x3B4559), rgb(0x252C3B)]
        ),
        (
            CGRect(x: 512, y: 512, width: 312, height: 312),
            pt(512, 224), pt(800, 512),
            [rgb(0x2B3344), rgb(0x1B212E)]
        ),
        (
            CGRect(x: 200, y: 200, width: 312, height: 312),
            pt(224, 512), pt(512, 800),
            [rgb(0x202634), rgb(0x141924)]
        ),
        (
            CGRect(x: 512, y: 200, width: 312, height: 312),
            pt(512, 512), pt(800, 800),
            [rgb(0x161B26), rgb(0x0D1017)]
        ),
    ]
    for facet in facets {
        cg.saveGState()
        cg.clip(to: facet.rect)
        let gradient = makeGradient(facet.colors, [0.0, 1.0])
        cg.drawLinearGradient(
            gradient,
            start: facet.start,
            end: facet.end,
            options: [.drawsBeforeStartLocation, .drawsAfterEndLocation]
        )
        cg.restoreGState()
    }
    cg.restoreGState()

    // Crisp machined top-left bevel sheen.
    cg.saveGState()
    cg.addPath(bevelPath)
    cg.setLineWidth(2.0)
    cg.setLineCap(.round)
    cg.replacePathWithStrokedPath()
    cg.clip()
    let rimGradient = makeGradient(
        [rgb(0xFFFFFF, 0.38), rgb(0xFFFFFF, 0.12), rgb(0xFFFFFF, 0.0)],
        [0.0, 0.45, 1.0]
    )
    cg.drawLinearGradient(
        rimGradient,
        start: pt(224, 224),
        end: pt(720, 720),
        options: [.drawsBeforeStartLocation, .drawsAfterEndLocation]
    )
    cg.restoreGState()

    cg.restoreGState()

    NSGraphicsContext.restoreGraphicsState()
    return rep
}

let entries: [(name: String, pixels: Int)] = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
]

for entry in entries {
    let rep = drawIcon(pixelSize: entry.pixels)
    guard let png = rep.representation(using: .png, properties: [:]) else {
        fputs("failed to encode \(entry.name)\n", stderr)
        exit(1)
    }
    try png.write(to: iconset.appendingPathComponent(entry.name))
}

let output = assets.appendingPathComponent("AppIcon.icns")
let iconutil = Process()
iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
iconutil.arguments = ["-c", "icns", iconset.path, "-o", output.path]
try iconutil.run()
iconutil.waitUntilExit()
try? FileManager.default.removeItem(at: iconset)
if iconutil.terminationStatus != 0 {
    fputs("iconutil failed\n", stderr)
    exit(1)
}
print("wrote \(output.path)")
