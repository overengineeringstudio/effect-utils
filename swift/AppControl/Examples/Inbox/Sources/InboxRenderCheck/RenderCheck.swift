// Approved offscreen same-view render, not a window screenshot or XCUITest.
// The external TS CLI drives this exact model through its normal broker connection.
//
// Phase handshake (all files live in the evidence directory passed as the only argument):
//   renderer writes render-initial.png, then waits for each launcher marker below.
//   render.archived-ready     → assert archive bug projections and work-01 detail Success/false at render-archived-idle.json's
//                               revision, write render-archived.png, touch render.archived-captured
//   render.warm-ready         → assert projected work-03 detail Success/false at render-warm-idle.json's revision,
//                               write render-warm.png, touch render.warm-captured
//   (no marker)               → sample MainActor state until the projected detail is Success/true, write render-optimistic.png
//   render.optimistic-receipt → assert the sampled revision equals render-optimistic.json's receipt revision, touch render.optimistic-captured
//   render.settled            → assert Success/false at render-idle.json's revision, write render-after-remote.png
// Detail assertions read InboxContent.renderCheckDetail: DetailPane's own projected detailView input, not a re-merge.
import AppKit
import SwiftUI
import AppControl
import InboxDomain

struct CheckFailure: Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

/// One offscreen bitmap of the hosting view.
@MainActor
func render(_ view: NSView) throws -> (png: Data, summary: String) {
    view.layoutSubtreeIfNeeded()
    view.displayIfNeeded()
    guard let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
        throw CheckFailure("could not allocate the offscreen view bitmap")
    }
    view.cacheDisplay(in: view.bounds, to: rep)
    var colors = Set<UInt32>()
    let step = max(1, min(rep.pixelsWide, rep.pixelsHigh) / 120)
    func byte(_ component: CGFloat) -> UInt32 { UInt32(max(0, min(1, component)) * 255) }
    for y in stride(from: 0, to: rep.pixelsHigh, by: step) {
        for x in stride(from: 0, to: rep.pixelsWide, by: step) {
            guard let color = rep.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
            colors.insert(byte(color.redComponent) << 24 | byte(color.greenComponent) << 16 | byte(color.blueComponent) << 8 | byte(color.alphaComponent))
        }
    }
    guard rep.pixelsWide > 0, rep.pixelsHigh > 0, colors.count >= 8 else {
        throw CheckFailure("offscreen capture is empty or blank")
    }
    guard let png = rep.representation(using: .png, properties: [:]) else { throw CheckFailure("PNG encoding failed") }
    return (png, "\(rep.pixelsWide)x\(rep.pixelsHigh), colors=\(colors.count)")
}

/// Captures once SwiftUI has repainted the committed state: retries until the pixels differ from
/// `previous`, failing if `stable` (the asserted model state) stops holding before the bitmap is taken.
@MainActor
func capture(_ view: NSView, to url: URL, changedFrom previous: Data?, stable: () -> Bool) async throws -> Data {
    let deadline = ContinuousClock.now.advanced(by: .seconds(2))
    while true {
        guard stable() else { throw CheckFailure("\(url.lastPathComponent): asserted state changed before capture") }
        let (png, summary) = try render(view)
        // Rendering is synchronous on the MainActor, so no commit can interleave between these checks.
        guard stable() else { throw CheckFailure("\(url.lastPathComponent): asserted state changed during capture") }
        if png != previous {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try png.write(to: url, options: .atomic)
            print("offscreen snapshot \(url.lastPathComponent): \(summary)")
            return png
        }
        if ContinuousClock.now >= deadline { throw CheckFailure("\(url.lastPathComponent): pixels did not change from the previous capture") }
        // Yield the main run loop so SwiftUI can apply the observed commit; `stable` is rechecked first.
        try await Task.sleep(for: .milliseconds(5))
    }
}

@MainActor
func waitFor(_ marker: URL, seconds: Int = 40) async throws {
    let deadline = ContinuousClock.now.advanced(by: .seconds(seconds))
    while !FileManager.default.fileExists(atPath: marker.path) {
        if ContinuousClock.now >= deadline { throw CheckFailure("launcher marker \(marker.lastPathComponent) never appeared") }
        try await Task.sleep(for: .milliseconds(5))
    }
}

func touch(_ marker: URL) throws {
    try Data().write(to: marker, options: .atomic)
}

/// Top-level `revision` of a CLI `--json` receipt (invoke or idle).
func receiptRevision(_ url: URL) throws -> Int {
    guard let object = try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any],
          let revision = object["revision"] as? Int else {
        throw CheckFailure("\(url.lastPathComponent) has no top-level revision")
    }
    return revision
}

/// The value the detail pane renders, from the test hook over DetailPane's own projected input.
struct DetailSample: Equatable, CustomStringConvertible {
    let tag: String
    let id: String?
    let starred: Bool?
    let revision: Int

    @MainActor init?(_ root: InboxContent) {
        guard let snapshot = root.renderCheckDetail else { return nil }
        switch snapshot.value {
        case .loading(let previous, _): tag = previous == nil ? "Loading" : "Loading(stale)"
        case .success: tag = "Success"
        case .failure(let error, let previous): tag = "Failure(\(error.tag))" + (previous == nil ? "" : "(stale)")
        }
        id = snapshot.value.previous?.id
        starred = snapshot.value.previous?.starred
        revision = snapshot.revision
    }
    func isSuccess(id: String, starred: Bool) -> Bool { tag == "Success" && self.id == id && self.starred == starred }
    var description: String { "\(tag) id=\(id ?? "nil") starred=\(starred.map(String.init) ?? "nil") revision=\(revision)" }
}

@MainActor
func verify(model: InboxModel, evidence: URL) async throws {
    func file(_ name: String) -> URL { evidence.appendingPathComponent(name) }
    _ = NSApplication.shared
    let root = InboxContent(model: model)
    let hosting = NSHostingView(rootView: root)
    hosting.frame = NSRect(x: 0, y: 0, width: 1100, height: 720)
    hosting.autoresizingMask = [.width, .height]
    let window = NSWindow(contentRect: hosting.frame, styleMask: .borderless, backing: .buffered, defer: true)
    window.isReleasedWhenClosed = false
    window.contentView = hosting
    defer { window.close() }
    // Never order the window onscreen, start a GUI job, or request capture permissions.
    var hookLog: [[String: Any]] = []
    func record(_ phase: String, _ sample: DetailSample?) {
        var entry: [String: Any] = ["phase": phase, "revision": model.control.revision]
        if let sample {
            entry["detail"] = ["tag": sample.tag, "id": sample.id.map { $0 as Any } ?? NSNull(),
                               "starred": sample.starred.map { $0 as Any } ?? NSNull(), "revision": sample.revision] as [String: Any]
        }
        hookLog.append(entry)
    }

    // Phase 0: initial list.
    try await Task.sleep(for: .milliseconds(100))
    guard root.renderCheckRowTitles == model.queries.items.value.map(\.title),
          root.renderCheckRowTitles.count == 12,
          root.renderCheckRowTitles.first == "Project kickoff",
          root.renderCheckDetail == nil else {
        throw CheckFailure("initial List/detail input does not match the typed snapshots")
    }
    let initialRevision = model.control.revision
    let initial = try await capture(hosting, to: file("render-initial.png"), changedFrom: nil) { model.control.revision == initialRevision }
    record("initial", nil)
    print("initial rendered List hook: rows=12, title=Project kickoff, no selection, revision=\(initialRevision)")

    // Phase 1: seeded detail-archive bug for work-01.
    // The launcher also idled the work-01 detail fetch the selection started, so no commit is pending.
    try await waitFor(file("render.archived-ready"))
    let archivedIdleRevision = try receiptRevision(file("render-archived-idle.json"))
    let expected = model.queries.items.value
    guard root.renderCheckRowTitles == expected.map(\.title),
          root.renderCheckRowIDs == expected.map(\.id),
          root.renderCheckRowIDs.count == 11,
          !root.renderCheckRowIDs.contains("work-01") else {
        throw CheckFailure("remote detail archive did not change the actual List input")
    }
    guard model.queries.selection.value?.id == "work-01",
          model.queries.selection.value?.archived == true,
          model.queries.counts.value.unreadByFolder.work == 4,
          model.queries.counts.value.filters.unread == 6,
          let archivedDetail = DetailSample(root), archivedDetail.isSuccess(id: "work-01", starred: false),
          archivedDetail.revision == archivedIdleRevision else {
        throw CheckFailure("seeded detail-archive projection diverged: \(DetailSample(root)?.description ?? "no selection")")
    }
    let archived = try await capture(hosting, to: file("render-archived.png"), changedFrom: initial) { DetailSample(root) == archivedDetail }
    record("archived", archivedDetail)
    try touch(file("render.archived-captured"))
    print("after remote archive: List rows=11, archived row absent, workBadge=4 (stale), unreadFilter=6, detail \(archivedDetail)")

    // Phase 2: work-03 selected with its projected detail warmed (launcher idled the shared fetch).
    try await waitFor(file("render.warm-ready"))
    let warmIdleRevision = try receiptRevision(file("render-warm-idle.json"))
    guard model.queries.selection.value?.id == "work-03",
          let warm = DetailSample(root), warm.isSuccess(id: "work-03", starred: false),
          warm.revision == warmIdleRevision,
          root.renderCheckStars["work-03"] == false else {
        throw CheckFailure("warm work-03 detail hook diverged: \(DetailSample(root)?.description ?? "no selection")")
    }
    let warmPNG = try await capture(hosting, to: file("render-warm.png"), changedFrom: archived) { DetailSample(root) == warm }
    record("warm", warm)
    try touch(file("render.warm-captured"))
    print("warm projected detail: \(warm)")

    // Phase 3: the launcher invokes starRemote(work-03,true) only after render.warm-captured exists.
    // Sample MainActor state while the remote task is pending: the optimistic commit is visible
    // before the server's rejection can roll it back on this same actor.
    let sampleDeadline = ContinuousClock.now.advanced(by: .seconds(30))
    var firstChange = DetailSample(root)
    while firstChange.map({ $0.revision == warm.revision }) ?? true {
        if ContinuousClock.now >= sampleDeadline { throw CheckFailure("optimistic detail never appeared") }
        try await Task.sleep(for: .milliseconds(1))
        firstChange = DetailSample(root)
    }
    guard let optimisticSample = firstChange, optimisticSample.isSuccess(id: "work-03", starred: true) else {
        throw CheckFailure("first post-command detail was not the optimistic star: \(firstChange?.description ?? "no selection")")
    }
    guard root.renderCheckStars["work-03"] == true else { throw CheckFailure("List star disagrees with optimistic detail") }
    let optimisticPNG = try await capture(hosting, to: file("render-optimistic.png"), changedFrom: warmPNG) { DetailSample(root) == optimisticSample }
    record("optimistic", optimisticSample)
    try await waitFor(file("render.optimistic-receipt"))
    let commandRevision = try receiptRevision(file("render-optimistic.json"))
    guard optimisticSample.revision == commandRevision else {
        throw CheckFailure("optimistic detail revision \(optimisticSample.revision) != starRemote receipt revision \(commandRevision)")
    }
    try touch(file("render.optimistic-captured"))
    print("optimistic projected detail at command revision: \(optimisticSample)")

    // Phase 4: rejection settled; launcher wrote the idle receipt.
    try await waitFor(file("render.settled"))
    let idleRevision = try receiptRevision(file("render-idle.json"))
    guard let rolledBack = DetailSample(root), rolledBack.isSuccess(id: "work-03", starred: false),
          rolledBack.revision == idleRevision,
          root.renderCheckStars["work-03"] == false,
          root.renderCheckRowIDs.count == 11,
          !root.renderCheckRowIDs.contains("work-01") else {
        throw CheckFailure("rollback detail hook diverged: \(DetailSample(root)?.description ?? "no selection")")
    }
    _ = try await capture(hosting, to: file("render-after-remote.png"), changedFrom: optimisticPNG) { DetailSample(root) == rolledBack }
    record("rollback", rolledBack)
    let log = try JSONSerialization.data(withJSONObject: hookLog, options: [.prettyPrinted, .sortedKeys])
    try log.write(to: file("render-hook.json"), options: .atomic)
    print("rolled back projected detail at idle revision: \(rolledBack)")
    print("ok: offscreen view render, not a window/XCUITest; same model instance driven by the TS broker")
}

@main struct RenderCheck {
    @MainActor static func main() async {
        do {
            guard CommandLine.arguments.count == 2 else {
                throw CheckFailure("usage: InboxRenderCheck <evidence-dir>")
            }
            let model = try InboxModel()
            let evidence = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask {
                    do { try await model.control.serve() }
                    catch { if !Task.isCancelled { throw error } }
                }
                group.addTask { try await verify(model: model, evidence: evidence) }
                _ = try await group.next()
                group.cancelAll()
                try await group.waitForAll()
            }
            await model.control.stop()
        } catch {
            FileHandle.standardError.write(Data("render check failed: \(error)\n".utf8))
            exit(1)
        }
    }
}
