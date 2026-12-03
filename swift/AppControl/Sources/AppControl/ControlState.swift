import Foundation
import Observation

/// A task-owned overlay over committed value state. Removing it never restores an old snapshot.
@MainActor public struct OptimisticPatch {
    let install: (UUID) -> Void
    let remove: (UUID) -> Void

    public static func combining(_ patches: [OptimisticPatch]) -> OptimisticPatch {
        OptimisticPatch(install: { id in for patch in patches { patch.install(id) } },
                        remove: { id in for patch in patches.reversed() { patch.remove(id) } })
    }
}

/// Use a value-type State. Queries read value; authoritative writes use commit.
/// Pending overlays are rebased over every committed write in insertion order.
@MainActor @Observable public final class ControlState<State: Sendable> {
    public private(set) var committed: State
    public private(set) var value: State
    @ObservationIgnored private var overlays: [(id: UUID, apply: @MainActor (inout State) -> Void)] = []

    public init(_ initial: State) { committed = initial; value = initial }

    public func commit(_ update: (inout State) -> Void) {
        update(&committed)
        // An authoritative write from a task absorbs that task's transform into base state.
        if let id = ControlTaskScope.overlayID { overlays.removeAll { $0.id == id } }
        rebuild()
        ControlTaskScope.publishAuthoritative?()
    }

    public func patch(_ apply: @escaping @MainActor (inout State) -> Void) -> OptimisticPatch {
        OptimisticPatch(install: { [self] id in
            precondition(!overlays.contains { $0.id == id }, "An optimistic patch can be installed once per attempt")
            overlays.append((id, apply))
            apply(&value)
        }, remove: { [self] id in
            guard let index = overlays.firstIndex(where: { $0.id == id }) else { return }
            overlays.remove(at: index)
            rebuild()
        })
    }

    private func rebuild() {
        var next = committed
        for overlay in overlays { overlay.apply(&next) }
        value = next
    }
}
