import AppKit
import SwiftUI

/// Profile icons (0.8.0): `avatar` = 1 + icon * 16 + colour, with icon 0–15 and colour 0–9;
/// 0 = not set. The same tables as the Android and Windows apps.
enum ProfileIcon {
    /// Material icons in index order (asset catalog "profile-…"), the same glyphs as Android.
    static let glyphs = [
        "person", "star", "favorite", "bolt", "eco", "local_fire_department", "landscape", "festival",
        "pedal_bike", "directions_car", "sailing", "flight", "medical_services", "laptop", "cell_tower", "home",
    ].map { "profile-" + $0 }

    static let names = ["Person", "Star", "Heart", "Bolt", "Leaf", "Flame", "Mountain", "Tent",
                        "Bicycle", "Car", "Boat", "Plane", "Medical", "Laptop", "Antenna", "House"]

    /// Glyph `i`, tinted by `foregroundColor`.
    static func glyph(_ i: Int, size: CGFloat) -> some View {
        Image(glyphs[i])
            .renderingMode(.template)
            .resizable()
            .interpolation(.high)
            .frame(width: size, height: size)
    }

    private static func hex(_ v: UInt32) -> Color {
        Color(red: Double((v >> 16) & 0xFF) / 255, green: Double((v >> 8) & 0xFF) / 255, blue: Double(v & 0xFF) / 255)
    }

    static let colors: [Color] = [
        0x0A84FF, 0x30B0C7, 0x34C759, 0xFFCC00, 0xFF9500, 0xFF3B30, 0xFF2D55, 0xAF52DE, 0xA2845E, 0x8E8E93,
    ].map(hex)

    static let colorNames = ["Blue", "Teal", "Green", "Yellow", "Orange", "Red", "Pink", "Purple", "Brown", "Grey"]

    static func encode(icon: Int, color: Int) -> UInt16 {
        UInt16(1 + icon * 16 + color)
    }

    /// nil for 0 (not set) and for values outside the tables.
    static func decode(_ avatar: UInt16) -> (icon: Int, color: Int)? {
        guard avatar > 0 else { return nil }
        let v = Int(avatar) - 1
        let icon = v / 16, color = v % 16
        guard icon < glyphs.count, color < colors.count else { return nil }
        return (icon, color)
    }
}

/// A profile icon: a white glyph on a coloured circle, or `fallback` when none is set.
struct ProfileAvatar<Fallback: View>: View {
    let avatar: UInt16
    let size: CGFloat
    let fallback: Fallback

    init(avatar: UInt16, size: CGFloat, @ViewBuilder fallback: () -> Fallback) {
        self.avatar = avatar
        self.size = size
        self.fallback = fallback()
    }

    var body: some View {
        if let a = ProfileIcon.decode(avatar) {
            Circle()
                .fill(ProfileIcon.colors[a.color])
                .overlay(
                    // As on Android: the glyph's 24-unit box is 56 % of the circle.
                    ProfileIcon.glyph(a.icon, size: size * 0.56)
                        .foregroundColor(.white)
                )
                .frame(width: size, height: size)
                .accessibilityHidden(true)
        } else {
            fallback
        }
    }
}

extension ProfileAvatar where Fallback == EmptyView {
    init(avatar: UInt16, size: CGFloat) {
        self.init(avatar: avatar, size: size) { EmptyView() }
    }
}

/// Settings › Profile icon: 16 icons, 10 colours and None.
struct ProfileIconPicker: View {
    @EnvironmentObject private var model: AppModel

    private let cell: CGFloat = 28

    var body: some View {
        let current = ProfileIcon.decode(model.avatar)
        let tint = ProfileIcon.colors[current?.color ?? 0]
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                ProfileAvatar(avatar: model.avatar, size: 34) {
                    Image(systemName: "person.crop.circle.fill")
                        .font(.system(size: 34))
                        .foregroundColor(.accentColor)
                        .frame(width: 34, height: 34)
                }
                Button("None") { model.setProfileAvatar(0) }
                    .disabled(model.avatar == 0)
            }
            LazyVGrid(columns: Array(repeating: GridItem(.fixed(cell), spacing: 6), count: 8), alignment: .leading, spacing: 6) {
                ForEach(0..<ProfileIcon.glyphs.count, id: \.self) { i in
                    let on = current?.icon == i
                    Button {
                        model.setProfileAvatar(ProfileIcon.encode(icon: i, color: current?.color ?? 0))
                    } label: {
                        Circle()
                            .fill(on ? tint : Color.secondary.opacity(0.15))
                            .overlay(
                                ProfileIcon.glyph(i, size: cell * 0.56)
                                    .foregroundColor(on ? .white : .primary)
                            )
                            .frame(width: cell, height: cell)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .help(ProfileIcon.names[i])
                    .accessibilityLabel(ProfileIcon.names[i])
                }
            }
            HStack(spacing: 8) {
                ForEach(0..<ProfileIcon.colors.count, id: \.self) { c in
                    let on = current?.color == c
                    Button {
                        model.setProfileAvatar(ProfileIcon.encode(icon: current?.icon ?? 0, color: c))
                    } label: {
                        Circle()
                            .fill(ProfileIcon.colors[c])
                            .frame(width: 20, height: 20)
                            .overlay(Circle().stroke(Color.primary.opacity(0.75), lineWidth: 2).padding(-3).opacity(on ? 1 : 0))
                            .padding(3)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .help(ProfileIcon.colorNames[c])
                    .accessibilityLabel(ProfileIcon.colorNames[c])
                }
            }
        }
        // Lines the row's label up with the None button.
        .alignmentGuide(.firstTextBaseline) { d in d[VerticalAlignment.top] + 22 }
        .disabled(!model.isRunning)
    }
}
