// Draws the app icon: a check brushed in ink on paper, signed with a red seal.
// Usage: swift assets/icon.swift <dir>.iconset && iconutil -c icns <dir>.iconset -o assets/sumi.icns
import AppKit

func color(_ hex: Int, _ alpha: CGFloat = 1) -> NSColor {
    NSColor(srgbRed: CGFloat(hex >> 16 & 255) / 255, green: CGFloat(hex >> 8 & 255) / 255,
            blue: CGFloat(hex & 255) / 255, alpha: alpha)
}

// A fixed seed, so every size shows the same stroke.
var seed: UInt64 = 20261216
func random(_ range: ClosedRange<CGFloat>) -> CGFloat {
    seed = seed &* 6364136223846793005 &+ 1442695040888963407
    return range.lowerBound + (range.upperBound - range.lowerBound) * CGFloat(seed >> 33) / CGFloat(1 << 31)
}
func smooth(_ a: CGFloat, _ b: CGFloat, _ x: CGFloat) -> CGFloat {
    let t = min(1, max(0, (x - a) / (b - a)))
    return t * t * (3 - 2 * t)
}
func bezier(_ p: [NSPoint], _ t: CGFloat) -> NSPoint {
    let u = 1 - t, w = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t]
    return NSPoint(x: zip(p, w).reduce(0) { $0 + $1.0.x * $1.1 }, y: zip(p, w).reduce(0) { $0 + $1.0.y * $1.1 })
}

let down = [NSPoint(x: 268, y: 560), NSPoint(x: 330, y: 520), NSPoint(x: 385, y: 440), NSPoint(x: 432, y: 338)]
let up = [NSPoint(x: 432, y: 338), NSPoint(x: 500, y: 470), NSPoint(x: 630, y: 655), NSPoint(x: 800, y: 762)]

/// One stroke made of many bristles. `width` is the width at each point, and `dry` is how
/// much of the ink has run out there.
func stroke(_ p: [NSPoint], bristles: Int, width: (CGFloat) -> CGFloat, dry: (CGFloat) -> CGFloat) {
    let steps = 260
    for b in 0..<bristles {
        let across = (CGFloat(b) + 0.5) / CGFloat(bristles) * 2 - 1
        let load = random(0...1), start = random(0...0.015), end = 1 - random(0...0.05)
        let wobble = random(0...6.28), thickness = random(1.3...2.3)
        var previous: NSPoint?
        for i in 0...steps {
            let t = CGFloat(i) / CGFloat(steps)
            let a = bezier(p, max(0, t - 0.004)), z = bezier(p, min(1, t + 0.004)), c = bezier(p, t)
            let length = max(0.001, hypot(z.x - a.x, z.y - a.y))
            let half = width(t) / 2 * (1 + 0.025 * sin(t * 9 + wobble))
            let q = NSPoint(x: c.x - (z.y - a.y) / length * across * half, y: c.y + (z.x - a.x) / length * across * half)
            // Bristles lift off one by one, and skip now and then just before.
            let left = load + 0.12 * sin(t * 37 + wobble) - dry(t)
            if let from = previous, t > start, t < end, left > 0 {
                let line = NSBezierPath()
                line.move(to: from); line.line(to: q)
                line.lineWidth = max(2.2, width(t) / CGFloat(bristles) * thickness * 1.5)
                line.lineCapStyle = .round
                color(0x1a1918, min(1, 0.55 + left * 3)).setStroke()
                line.stroke()
            }
            previous = q
        }
    }
}

func icon(_ n: Int) -> NSBitmapImageRep {
    seed = 20261216
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: n, pixelsHigh: n, bitsPerSample: 8, samplesPerPixel: 4,
                               hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let scale = CGFloat(n) / 1024
    let transform = NSAffineTransform(); transform.scale(by: scale); transform.concat()

    // Apple's grid: an 824 pt body centered in 1024.
    let body = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824), xRadius: 185, yRadius: 185)
    NSGraphicsContext.saveGraphicsState()
    let shadow = NSShadow()
    shadow.shadowColor = color(0, 0.3); shadow.shadowBlurRadius = 24 * scale; shadow.shadowOffset = NSSize(width: 0, height: -10 * scale)
    shadow.set(); color(0xf1ede6).setFill(); body.fill()
    NSGraphicsContext.restoreGraphicsState()
    NSGradient(starting: color(0xfefdfb), ending: color(0xf0ece4))!.draw(in: body, angle: -90)

    // Small sizes need a heavier stroke, and dry streaks would only blur it.
    let small = n <= 64
    let weight: CGFloat = small ? 1.25 : 1
    stroke(down, bristles: 90, width: { t in weight * (30 + 88 * smooth(0, 0.2, t) - 14 * sin(t * 3.1) - 13 * smooth(0.7, 1, t)) },
           dry: { _ in -0.5 })
    // The brush rests where it turns.
    color(0x1a1918).setFill()
    let rest = NSBezierPath(ovalIn: NSRect(x: -53 * weight, y: -53 * weight, width: 106 * weight, height: 106 * weight))
    let turn = NSAffineTransform(); turn.translateX(by: 433, yBy: 341); turn.rotate(byDegrees: 20)
    rest.transform(using: turn as AffineTransform); rest.fill()
    stroke(up, bristles: 110, width: { t in weight * (102 - 28 * smooth(0, 0.4, t) + 20 * smooth(0.35, 0.75, t) - 62 * smooth(0.72, 1, t)) },
           dry: { t in small ? -0.5 : -0.25 + 1.05 * smooth(0.3, 1, t) })

    // A seal in the corner, like the one that signs a piece of calligraphy.
    let side: CGFloat = small ? 150 : 112
    color(0xc43e26).setFill()
    NSBezierPath(roundedRect: NSRect(x: 792 - side, y: 232, width: side, height: side), xRadius: side * 0.2, yRadius: side * 0.2).fill()
    NSGraphicsContext.restoreGraphicsState()
    return rep
}

let directory = URL(fileURLWithPath: CommandLine.arguments[1])
try! FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
for points in [16, 32, 128, 256, 512] {
    for (scale, suffix) in [(1, ""), (2, "@2x")] {
        let file = directory.appendingPathComponent("icon_\(points)x\(points)\(suffix).png")
        try! icon(points * scale).representation(using: .png, properties: [:])!.write(to: file)
    }
}
