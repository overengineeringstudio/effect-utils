import InboxDomain
import AppControl

@main struct InboxHeadless {
    @MainActor static func main() async throws {
        let model = try InboxModel()
        try await model.control.serve()
    }
}
