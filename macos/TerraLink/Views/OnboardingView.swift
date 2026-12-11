import SwiftUI

/// PRD §5.1 — single-screen identity setup.
struct OnboardingView: View {
    @EnvironmentObject private var model: AppModel
    @State private var name: String = ""

    var body: some View {
        VStack(spacing: 18) {
            Image(systemName: "antenna.radiowaves.left.and.right")
                .font(.system(size: 52, weight: .semibold))
                .foregroundColor(.accentColor)
            Text("TerraLink")
                .font(.largeTitle.bold())
            Text("Off-grid messaging and voice over local Wi-Fi, hotspots and Wi-Fi Direct.\nNo internet, no accounts — your identity is a key generated on this Mac.")
                .multilineTextAlignment(.center)
                .foregroundColor(.secondary)
                .frame(maxWidth: 440)
            TextField("Display name", text: $name)
                .textFieldStyle(.roundedBorder)
                .frame(width: 280)
                .onSubmit(start)
            Button("Start Radio", action: start)
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty)
            if let err = model.lastError {
                Text(err).foregroundColor(.red).font(.callout)
            }
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onAppear {
            name = model.displayName.isEmpty ? (Host.current().localizedName ?? "") : model.displayName
        }
    }

    private func start() {
        model.displayName = name
        model.start()
    }
}
