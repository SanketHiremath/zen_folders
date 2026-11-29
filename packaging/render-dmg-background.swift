// Draws the installer window background.
// swift packaging/render-dmg-background.swift <out.png> <scale> <version>
import AppKit

let args = CommandLine.arguments
guard args.count == 4, let scale = Double(args[2]) else { exit(1) }
let version = args[3]
let W = 660.0, H = 400.0
let px = (Int(W * scale), Int(H * scale))
guard let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px.0, pixelsHigh: px.1, bitsPerSample: 8,
                                 samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                 colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0) else { exit(1) }
rep.size = NSSize(width: W, height: H) // draw in points; the rep holds scale× pixels
NSGraphicsContext.saveGraphicsState()
let ctx = NSGraphicsContext(bitmapImageRep: rep)!
NSGraphicsContext.current = ctx
let cg = ctx.cgContext

func rgb(_ hex: UInt32, _ a: CGFloat = 1) -> NSColor {
    NSColor(srgbRed: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255, blue: CGFloat(hex & 0xff) / 255, alpha: a)
}
// AppKit's origin is bottom-left; convert from top-left design coordinates.
func y(_ top: Double) -> Double { H - top }

// Background gradient.
NSGradient(starting: rgb(0xF6F9FF), ending: rgb(0xE2EBFA))!.draw(in: NSRect(x: 0, y: 0, width: W, height: H), angle: -90)

// Soft glows in the icon's palette.
func glow(_ cx: Double, _ cy: Double, _ r: Double, _ color: NSColor) {
    let g = NSGradient(colors: [color, color.withAlphaComponent(0)])!
    g.draw(fromCenter: NSPoint(x: cx, y: y(cy)), radius: 0, toCenter: NSPoint(x: cx, y: y(cy)), radius: r, options: [])
}
glow(80, 60, 260, rgb(0x5B9BFF, 0.22))
glow(600, 360, 280, rgb(0x22C1C3, 0.16))
glow(560, 40, 180, rgb(0x2447C8, 0.10))

// Title + hint.
func text(_ s: String, _ size: CGFloat, _ weight: NSFont.Weight, _ color: NSColor, top: Double) {
    let p = NSMutableParagraphStyle(); p.alignment = .center
    let attrs: [NSAttributedString.Key: Any] = [.font: NSFont.systemFont(ofSize: size, weight: weight), .foregroundColor: color, .paragraphStyle: p, .kern: size > 20 ? -0.4 : 0]
    let str = NSAttributedString(string: s, attributes: attrs)
    let h = str.size().height
    str.draw(in: NSRect(x: 0, y: y(top) - h, width: W, height: h))
}
text("Zen Folders", 28, .bold, rgb(0x16213F), top: 34)
text("Drag Zen Folders to your Applications folder to install", 14, .regular, rgb(0x55648A), top: 74)

// Arrow between the two icon positions (icons centred at x=170 and x=490, y=205).
let arrowY = y(205)
cg.saveGState()
let path = NSBezierPath()
path.move(to: NSPoint(x: 262, y: arrowY))
path.curve(to: NSPoint(x: 392, y: arrowY), controlPoint1: NSPoint(x: 300, y: arrowY + 26), controlPoint2: NSPoint(x: 354, y: arrowY + 26))
path.lineWidth = 7
path.lineCapStyle = .round
let shadow = NSShadow(); shadow.shadowColor = rgb(0x2447C8, 0.25); shadow.shadowBlurRadius = 8; shadow.shadowOffset = NSSize(width: 0, height: -2)
shadow.set()
rgb(0x3D72F0).setStroke()
path.stroke()
let head = NSBezierPath()
head.move(to: NSPoint(x: 376, y: arrowY + 20))
head.line(to: NSPoint(x: 398, y: arrowY - 1))
head.line(to: NSPoint(x: 370, y: arrowY - 8))
head.lineWidth = 7
head.lineCapStyle = .round
head.lineJoinStyle = .round
head.stroke()
cg.restoreGState()

// Footer.
text("Version \(version)", 11, .medium, rgb(0x8A97B3), top: 368)

NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: args[1]))
