// Renders the TerraLink app icon (same artwork as android/.../drawable/ic_launcher.xml)
// onto a macOS-style rounded square. Usage: swift tools/make_icon.swift out.png
import AppKit

let size: CGFloat = 1024
let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon_1024.png"
let cs = CGColorSpace(name: CGColorSpace.sRGB)!
let ctx = CGContext(data: nil, width: Int(size), height: Int(size), bitsPerComponent: 8, bytesPerRow: 0,
                    space: cs, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
// Flip to top-left origin so the Android path coordinates apply directly.
ctx.translateBy(x: 0, y: size)
ctx.scaleBy(x: 1, y: -1)

// macOS icon grid: 824 px body inset 100 px, continuous-ish corner radius.
let body = CGRect(x: 100, y: 100, width: 824, height: 824)
let shape = CGPath(roundedRect: body, cornerWidth: 185, cornerHeight: 185, transform: nil)
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: -10), blur: 24, color: CGColor(gray: 0, alpha: 0.35))
ctx.addPath(shape)
ctx.setFillColor(CGColor(srgbRed: 0x0F / 255, green: 0x76 / 255, blue: 0x6E / 255, alpha: 1))
ctx.fillPath()
ctx.restoreGState()

// Android viewport 108×108; show the region [9, 99] (like the launcher mask) inside the body.
let v0: CGFloat = 9, vSpan: CGFloat = 90
let k = body.width / vSpan
func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: body.minX + (x - v0) * k, y: body.minY + (y - v0) * k) }

ctx.addPath(shape)
ctx.clip()
let white = CGColor(gray: 1, alpha: 1)
ctx.setFillColor(white)
// Antenna dot: circle r=6 centred (54, 56).
let c = p(54, 56)
ctx.fillEllipse(in: CGRect(x: c.x - 6 * k, y: c.y - 6 * k, width: 12 * k, height: 12 * k))
// Mast: M51,58 h6 l4,30 h-14 z
ctx.move(to: p(51, 58)); ctx.addLine(to: p(57, 58)); ctx.addLine(to: p(61, 88)); ctx.addLine(to: p(47, 88))
ctx.closePath(); ctx.fillPath()
// Radio waves: arcs centred on (54, 56), radii ~17 and ~29, ±45° on each side.
ctx.setStrokeColor(white)
ctx.setLineWidth(4 * k)
ctx.setLineCap(.round)
// Android arcs "M42,44 a17,17 … 0,24" and "M34,36 a29,29 … 0,40": circle through the endpoints,
// centre on y=56 to the right (left arcs) or left (right arcs).
func arcs(radius r: CGFloat, chordX: CGFloat, halfChord h: CGFloat) {
    let offset = (r * r - h * h).squareRoot()
    let a = atan2(h, offset)
    let left = p(chordX + offset, 56)
    ctx.addArc(center: left, radius: r * k, startAngle: .pi - a, endAngle: .pi + a, clockwise: false)
    ctx.strokePath()
    let right = p(108 - chordX - offset, 56)
    ctx.addArc(center: right, radius: r * k, startAngle: -a, endAngle: a, clockwise: false)
    ctx.strokePath()
}
arcs(radius: 17, chordX: 42, halfChord: 12)
arcs(radius: 29, chordX: 34, halfChord: 20)

let img = ctx.makeImage()!
let rep = NSBitmapImageRep(cgImage: img)
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))
print("wrote \(out)")
