import SwiftUI
import AppKit

@MainActor private final class ConnectionLifetime {
    private var connection: Task<Void, Never>?
    private var restartRequested = false

    func start(_ model: any ControlModel) {
        if let connection {
            restartRequested = connection.isCancelled
            return
        }
        connection = Task { [weak self, control = model.control] in
            do { try await control.run() }
            catch is CancellationError {}
            catch { NSLog("AppControl: %@", String(describing: error)) }
            await control.stop()
            guard let self else { return }
            self.connection = nil
            if self.restartRequested {
                self.restartRequested = false
                self.start(model)
            }
        }
    }

    func stop() { restartRequested = false; connection?.cancel() }
    deinit { connection?.cancel() }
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
            guard let error else { return }
            let alert = NSAlert()
            alert.messageText = error.tag
            alert.informativeText = error.message
            if let window = NSApp.keyWindow { alert.beginSheetModal(for: window) }
            else { alert.runModal() }
            model.control.dismissError()
        }
    }
}

extension Scene {
    /// Enables development control for this scene. The scene owns cancellation.
    @MainActor public func appControl<Model: ControlModel>(_ model: Model) -> some Scene {
        ControlledScene(content: self, model: model)
    }
}
