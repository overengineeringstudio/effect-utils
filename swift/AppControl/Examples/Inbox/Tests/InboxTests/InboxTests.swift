import Testing
import InboxDomain
import AppControl

@Suite @MainActor struct InboxTests {
    @Test func detailArchiveRetainsSeededStaleBadge() async throws {
        let model = try InboxModel()
        #expect(model.queries.items.value.count == 12)
        _ = try model.commands.open(id: "work-01")
        _ = try model.commands.markUnread(id: "work-01")
        _ = try model.commands.archive(id: "work-01", from: .detail)
        #expect(model.queries.selection.value?.archived == true)
        #expect(model.queries.counts.value.unreadByFolder.work == 4)
        #expect(model.queries.counts.value.filters.unread == 6)
        #expect(!model.queries.items.value.contains { $0.id == "work-01" })
        await model.control.stop()
    }
    @Test func undoRestoresOldestNotToastItem() async throws {
        let model = try InboxModel()
        _ = try model.commands.archive(id: "work-01", from: .list)
        _ = try model.commands.archive(id: "work-02", from: .list)
        #expect(model.queries.view.value.toast?.contains("Review proposal") == true)
        _ = try model.commands.undo()
        #expect(model.queries.items.value.contains { $0.id == "work-01" })
        #expect(!model.queries.items.value.contains { $0.id == "work-02" })
        await model.control.stop()
    }
    @Test func syncKeepsUnreadTabStaleUntilNavigation() async throws {
        let model = try InboxModel()
        _ = try model.commands.setFilter(filter: .unread)
        let receipt = try model.commands.sync()
        #expect(receipt.result.name == "sync")
        #expect(model.queries.view.value.syncStatus == .syncing)
        _ = try await model.control.dispatch("app.idle")
        #expect(model.queries.items.value.count == 10)
        #expect(model.queries.counts.value.filters.unread == 7)
        _ = try model.commands.setFilter(filter: .all)
        #expect(model.queries.counts.value.filters.unread == 10)
        await model.control.stop()
    }
    @Test func optimisticStarAndStaleRefetchUseIndependentServerState() async throws {
        let model = try InboxModel()
        #expect(model.queries.detailView(id: "work-01").value.isLoading)
        #expect(model.queries.itemDetail(id: "work-01").value.isLoading)
        let pending = try await model.control.dispatch("app.tasks")
        #expect(pending["value"].elements?.count == 1)
        _ = try await model.control.dispatch("app.idle")
        let optimistic = try model.commands.starRemote(id: "work-01", starred: true)
        #expect(model.queries.detailView(id: "work-01").revision == optimistic.revision)
        #expect(model.queries.detailView(id: "work-01").value.previous?.starred == true)
        #expect(model.queries.stars.value["work-01"] == true)
        _ = try await model.control.dispatch("app.idle")
        if case .success(let detail) = model.queries.itemDetail(id: "work-01").value { #expect(!detail.starred) }
        else { Issue.record("Expected cached success") }
        _ = try model.commands.refetchDetail(id: "work-01")
        if case .loading(let old, _) = model.queries.itemDetail(id: "work-01").value { #expect(old?.starred == false) }
        else { Issue.record("Expected stale revalidation") }
        if case .loading(let old, _) = model.queries.detailView(id: "work-01").value { #expect(old?.starred == true) }
        else { Issue.record("Expected rendered stale detail with committed overlay") }
        _ = try await model.control.dispatch("app.idle")
        if case .success(let detail) = model.queries.itemDetail(id: "work-01").value { #expect(detail.starred) }
        else { Issue.record("Expected updated server value") }
        await model.control.stop()
    }
    @Test func rejectedStarRollsBackBeforeFailedTaskIsReported() async throws {
        let model = try InboxModel()
        #expect(model.queries.detailView(id: "work-03").value.isLoading)
        _ = try await model.control.dispatch("app.idle")
        let optimistic = try model.commands.starRemote(id: "work-03", starred: true)
        #expect(model.queries.detailView(id: "work-03").revision == optimistic.revision)
        #expect(model.queries.detailView(id: "work-03").value.previous?.starred == true)
        #expect(model.queries.itemDetail(id: "work-03").value.previous?.starred == false)
        #expect(model.queries.stars.value["work-03"] == true)
        let idle = try await model.control.dispatch("app.idle")
        #expect(model.queries.stars.value["work-03"] == false)
        #expect(model.queries.detailView(id: "work-03").value.previous?.starred == false)
        #expect(idle["revision"] == .number(Double(model.queries.detailView(id: "work-03").revision)))
        #expect(idle["tasks"].elements?.last?["error"]["tag"] == .string("RemoteRejected"))
        await model.control.stop()
    }
    @Test func missingDetailFailureIsForwardedWithoutAnotherFetch() async throws {
        let model = try InboxModel()
        #expect(model.queries.detailView(id: "missing").value.isLoading)
        _ = try await model.control.dispatch("app.idle")
        if case .failure(let error, let previous) = model.queries.detailView(id: "missing").value {
            #expect(error.tag == "ItemNotFound")
            #expect(previous == nil)
        } else { Issue.record("Expected projected missing-detail failure") }
        let tasks = try await model.control.dispatch("app.tasks")
        #expect(tasks["value"].elements?.count == 1)
        await model.control.stop()
    }
    @Test func outcomeProbeFindsOlderRetainedTaskAndRejectsNonPositiveIdentifiers() async throws {
        let model = try InboxModel()
        let first = try model.commands.probeTaskFailure(mode: .undeclared).result
        _ = try model.commands.probeTaskFailure(mode: .invalidData)
        _ = try await model.control.dispatch("app.idle")
        let frame = try await model.control.dispatch("app.wait", params: .object([
            "query": .string("probeTaskOutcome"), "input": .object(["taskId": .number(Double(first.id))]),
            "predicate": .object(["pointer": .string("/_tag"), "op": .string("equals"), "value": .string("Success")]),
        ]))
        #expect(frame["value"]["value"]["status"] == .string("failed"))
        for (method, params) in [
            ("app.query", JSON.object(["name": .string("probeTaskOutcome"), "input": .object(["taskId": .number(0)])])),
            ("app.invoke", JSON.object(["name": .string("probeRelease"), "input": .object([
                "channel": .string("save"), "key": .string("one"), "call": .number(0), "ok": .bool(true),
            ])])),
        ] {
            do { _ = try await model.control.dispatch(method, params: params); Issue.record("Expected invalid positive integer") }
            catch { #expect((error as? ControlError)?.tag == "InvalidInput") }
        }
        await model.control.stop()
    }

    @Test func fallbackProbesPreserveMessagesAndOmitInvalidPayloads() async throws {
        let model = try InboxModel()
        for mode in [ProbeFailureMode.undeclared, .invalidData] {
            let message = mode == .undeclared ? "Probe undeclared failure" : "Probe invalid data"
            _ = try model.commands.probeTaskFailure(mode: mode)
            _ = model.queries.probeQueryFailure(mode: mode)
            _ = try await model.control.dispatch("app.idle")
            let error = try #require(model.control.latestTask(command: "probeTaskFailure")?.error)
            #expect(error == ControlError("TaskFailed", message))
            if case .failure(let failure, _) = model.queries.probeQueryFailure(mode: mode).value {
                #expect(failure == error)
            } else { Issue.record("Expected probe query failure") }
            #expect(model.control.latestTask(command: "probeQueryFailure.fetch")?.error == error)
        }
        await model.control.stop()
    }
}
