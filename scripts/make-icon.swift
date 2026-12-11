// Draws the MaxSweep app icon (1024x1024 PNG) with CoreGraphics.
// The motif is the app's own disk map: coloured columns on the left, empty on the right.
// Usage: swift scripts/make-icon.swift assets/icon-1024.png
//        swift scripts/make-icon.swift assets/grid-layer.png layer   (grid only, transparent,
//        for the layered .icon that macOS 26+ uses for its Clear / Tinted icon styles)

import AppKit
import CoreGraphics

let size: CGFloat = 1024
let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon-1024.png"
let layerOnly = CommandLine.arguments.count > 2 && CommandLine.arguments[2] == "layer"

let space = CGColorSpace(name: CGColorSpace.sRGB)!
let ctx = CGContext(data: nil, width: Int(size), height: Int(size), bitsPerComponent: 8,
                    bytesPerRow: 0, space: space,
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!

func rgb(_ hex: UInt32, _ a: CGFloat = 1) -> CGColor {
    CGColor(srgbRed: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255,
            blue: CGFloat(hex & 0xff) / 255, alpha: a)
}

// 1. The tile: macOS icon grid leaves ~100 px of margin around an 824 px squircle.
let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
let tilePath = CGPath(roundedRect: tile, cornerWidth: 186, cornerHeight: 186, transform: nil)

if !layerOnly {
// Soft drop shadow under the tile
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: -14), blur: 40, color: rgb(0x000000, 0.55))
ctx.addPath(tilePath)
ctx.setFillColor(rgb(0x0c0c10))
ctx.fillPath()
ctx.restoreGState()

// Dark vertical gradient fill
ctx.saveGState()
ctx.addPath(tilePath)
ctx.clip()
let bg = CGGradient(colorsSpace: space, colors: [rgb(0x22222b), rgb(0x0b0b0f)] as CFArray, locations: [0, 1])!
ctx.drawLinearGradient(bg, start: CGPoint(x: 0, y: tile.maxY), end: CGPoint(x: 0, y: tile.minY), options: [])
ctx.restoreGState()

// Thin light rim
ctx.addPath(tilePath)
ctx.setStrokeColor(rgb(0xffffff, 0.10))
ctx.setLineWidth(3)
ctx.strokePath()
}

// 2. The block map: 6 columns x 6 rows, filled column by column from the left.
let palette: [UInt32] = [0x8B3DFF, 0xFF2E88, 0x2F6BFF, 0x3DD65A, 0x22C7E0, 0xFFD62E]
let cols = 6, rows = 6
let gap: CGFloat = 22
let gridSide: CGFloat = 560
let cell = (gridSide - gap * CGFloat(cols - 1)) / CGFloat(cols)
let origin = CGPoint(x: (size - gridSide) / 2, y: (size - gridSide) / 2)
let filled = 22 // squares with a colour; the rest are free space

for i in 0..<(cols * rows) {
    let col = i / rows
    let row = i % rows
    let r = CGRect(x: origin.x + CGFloat(col) * (cell + gap),
                   y: origin.y + CGFloat(rows - 1 - row) * (cell + gap),
                   width: cell, height: cell)
    let p = CGPath(roundedRect: r, cornerWidth: 16, cornerHeight: 16, transform: nil)
    if i < filled {
        let base = palette[min(i / 4, palette.count - 1)]
        ctx.saveGState()
        ctx.setShadow(offset: .zero, blur: 22, color: rgb(base, 0.45))
        ctx.addPath(p)
        ctx.setFillColor(rgb(base))
        ctx.fillPath()
        ctx.restoreGState()
        // top highlight
        ctx.saveGState()
        ctx.addPath(p)
        ctx.clip()
        let hl = CGGradient(colorsSpace: space, colors: [rgb(0xffffff, 0.35), rgb(0xffffff, 0)] as CFArray, locations: [0, 1])!
        ctx.drawLinearGradient(hl, start: CGPoint(x: 0, y: r.maxY), end: CGPoint(x: 0, y: r.midY), options: [])
        ctx.restoreGState()
    } else {
        ctx.addPath(p)
        ctx.setFillColor(layerOnly ? rgb(0xffffff, 0.18) : rgb(0x15151a))
        ctx.fillPath()
        ctx.addPath(p)
        ctx.setStrokeColor(rgb(0xffffff, 0.08))
        ctx.setLineWidth(2)
        ctx.strokePath()
    }
}

// 3. A soft sheen across the top half of the tile.
if !layerOnly {
ctx.saveGState()
ctx.addPath(tilePath)
ctx.clip()
let sheen = CGGradient(colorsSpace: space, colors: [rgb(0xffffff, 0.07), rgb(0xffffff, 0)] as CFArray, locations: [0, 1])!
ctx.drawLinearGradient(sheen, start: CGPoint(x: 0, y: tile.maxY), end: CGPoint(x: 0, y: tile.midY), options: [])
ctx.restoreGState()
}

// Save
let img = ctx.makeImage()!
let rep = NSBitmapImageRep(cgImage: img)
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))
print("icon written to \(out)")
