#if canImport(SwiftUI)
import SwiftUI
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

@MainActor private enum NativeErrorPresenter {
    static func present(_ error: ControlError) -> Bool {
        #if canImport(AppKit)
        let alert = NSAlert()
        alert.messageText = error.tag
        alert.informativeText = error.message
        if let window = NSApp.keyWindow { alert.beginSheetModal(for: window) }
        else { alert.runModal() }
        return true
        #elseif canImport(UIKit)
        guard let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene })
            .first(where: { $0.activationState == .foregroundActive }),
              var presenter = scene.windows.first(where: \.isKeyWindow)?.rootViewController else { return false }
        while let presented = presenter.presentedViewController { presenter = presented }
        guard !presenter.isBeingDismissed else { return false }
        let alert = UIAlertController(title: error.tag, message: error.message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        presenter.present(alert, animated: true)
        return true
        #else
        return false
        #endif
    }
}

@MainActor final class ConnectionLifetime {
    private var connection: Task<Void, Never>?
    private var restartRequested = false
    private var control: AppControl?

    func start(_ model: any ControlModel) {
        control = model.control
        if let connection {
            restartRequested = connection.isCancelled
            return
        }
        connection = Task { [weak self, control = model.control] in
            do { try await control.run() }
            catch is CancellationError {}
            catch { NSLog("AppControl: %@", String(describing: error)) }
            guard let self else { return }
            self.connection = nil
            if self.restartRequested {
                self.restartRequested = false
                self.start(model)
            }
        }
    }

    func stop() { restartRequested = false; connection?.cancel() }
    func close() async {
        stop()
        await connection?.value
        await control?.stop()
        control = nil
    }

    deinit {
        connection?.cancel()
        let control = control
        Task { @MainActor in await control?.stop() }
    }
}

@MainActor private struct ControlledScene<Content: Scene, Model: ControlModel>: Scene {
    let content: Content
    let model: Model
    @Environment(\.scenePhase) private var phase
    @State private var lifetime = ConnectionLifetime()

    var body: some Scene {
        content.onChange(of: phase, initial: true) { _, phase in
            #if DEBUG
            if phase == .background { lifetime.stop() }
            else { lifetime.start(model) }
            #endif
        }
        .onChange(of: model.control.commandError) { _, error in
            guard let error, NativeErrorPresenter.present(error) else { return }
            model.control.dismissError()
        }
    }
}

extension Scene {
    /// The scene owns the app scope. Backgrounding detaches only the Debug transport.
    @MainActor public func appControl<Model: ControlModel>(_ model: Model) -> some Scene {
        ControlledScene(content: self, model: model)
    }
}
#endif
