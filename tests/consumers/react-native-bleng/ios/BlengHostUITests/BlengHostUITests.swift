import UIKit
import XCTest

final class BlengHostUITests: XCTestCase {
  override func setUpWithError() throws {
    continueAfterFailure = false
  }

  @MainActor
  func testFormalLifecycleCanStartAndClose() throws {
    try XCTSkipIf(ProcessInfo.processInfo.environment["BLENG_SYSTEM_PROBE"] != nil)
    let app = XCUIApplication()
    app.launch()
    defer { app.terminate() }

    let state = app.staticTexts["session-state"]
    XCTAssertTrue(state.waitForExistence(timeout: 30))
    XCTAssertEqual(state.label, "idle")

    app.buttons["start-session"].tap()
    XCTAssertTrue(waitForLabel("started", on: state, timeout: 30))

    app.buttons["close-session"].tap()
    XCTAssertTrue(waitForLabel("closed", on: state, timeout: 30))
  }

  @MainActor
  func testFormalWorkbenchNavigationPreservesTheSameRun() throws {
    try XCTSkipIf(ProcessInfo.processInfo.environment["BLENG_SYSTEM_PROBE"] != nil)
    let app = XCUIApplication()
    app.launch()
    defer { app.terminate() }

    let state = app.staticTexts["session-state"]
    XCTAssertTrue(state.waitForExistence(timeout: 30))
    XCTAssertEqual(app.staticTexts["workbench-page"].label, "Tests")

    app.buttons["workbench-evidence"].tap()
    XCTAssertTrue(waitForLabel("Evidence", on: app.staticTexts["workbench-page"], timeout: 5))
    XCTAssertTrue(app.staticTexts["lifecycle-evidence"].label.contains("No run has been requested."))

    app.buttons["workbench-tests"].tap()
    XCTAssertTrue(waitForLabel("Tests", on: app.staticTexts["workbench-page"], timeout: 5))
    app.buttons["start-session"].tap()
    XCTAssertTrue(waitForLabel("started", on: state, timeout: 30))

    app.buttons["workbench-evidence"].tap()
    XCTAssertTrue(waitForLabel("Evidence", on: app.staticTexts["workbench-page"], timeout: 5))
    XCTAssertTrue(app.staticTexts["lifecycle-evidence"].label.contains("start: succeeded"))

    app.buttons["workbench-current"].tap()
    XCTAssertTrue(waitForLabel("Current run", on: app.staticTexts["workbench-page"], timeout: 5))
    XCTAssertTrue(app.staticTexts["adapter-state"].waitForExistence(timeout: 5))
    XCTAssertEqual(state.label, "started")

    app.buttons["close-session"].tap()
    XCTAssertTrue(waitForLabel("closed", on: state, timeout: 30))
  }

  @MainActor
  func testInspectRadio() throws {
    try probe(.inspectRadio)
  }

  @MainActor
  func testCycleRadio() throws {
    try probe(.cycleRadio)
  }

  @MainActor
  func testInspectPermission() throws {
    try probe(.inspectPermission)
  }

  @MainActor
  func testCyclePermission() throws {
    try probe(.cyclePermission)
  }

  @MainActor
  private func probe(_ action: SettingsProbe.Action) throws {
    #if targetEnvironment(simulator) || targetEnvironment(macCatalyst)
      throw XCTSkip("Settings probes require a physical iPhone")
    #else
      let environment = ProcessInfo.processInfo.environment
      guard UIDevice.current.model == "iPhone", !ProcessInfo.processInfo.isiOSAppOnMac,
        environment["BLENG_SYSTEM_PROBE"] == action.rawValue,
        let runID = environment["BLENG_RUN_ID"], UUID(uuidString: runID)?.uuidString.lowercased() == runID
      else { throw XCTSkip("Requires an explicit iPhone Settings action and canonical run UUID") }

      // Let Swift cleanup run even if XCTest records a failure during a UI event.
      continueAfterFailure = true
      try SettingsProbe(action: action, runID: runID).run()
    #endif
  }

  @MainActor
  private func waitForLabel(
    _ expected: String,
    on element: XCUIElement,
    timeout: TimeInterval
  ) -> Bool {
    let predicate = NSPredicate(format: "label == %@", expected)
    let expectation = XCTNSPredicateExpectation(predicate: predicate, object: element)
    return XCTWaiter.wait(for: [expectation], timeout: timeout) == .completed
  }
}

/// The caller owns the device lease and host lifecycle. Only Settings is activated here.
@MainActor
private struct SettingsProbe {
  enum Action: String {
    case inspectRadio = "inspect-radio"
    case cycleRadio = "cycle-radio"
    case inspectPermission = "inspect-permission"
    case cyclePermission = "cycle-permission"
  }

  private enum Failure: Error {
    case interrupted, ambiguousControl, unsafeNavigation, unavailableSwitch
    case baselineNotOn, offNotObserved, offNotHeld, restorationFailed
  }

  let action: Action
  let runID: String
  private let settings = XCUIApplication(bundleIdentifier: "com.apple.Preferences")
  private var stage: String { settings.state == .runningForeground ? "foreground" : "background" }
  private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
  // BlengHost/Info.plist CFBundleDisplayName, never supplied by the runner.
  private let hostName = "BlengHost"
  private let bluetooth = ["Bluetooth", "蓝牙"]
  private let privacy = ["Privacy & Security", "隐私与安全性", "隐私与安全", "隐私和安全性"]

  private var isRadio: Bool { action == .inspectRadio || action == .cycleRadio }

  init(action: Action, runID: String) {
    self.action = action
    self.runID = runID
  }

  func run() throws {
    let initial: (toggle: XCUIElement, on: Bool)
    do {
      try open()
      initial = try readySwitch()
    } catch {
      let bar = settings.navigationBars
      let lists = settings.collectionViews
      let entry = identified(settings.descendants(matching: .any), "com.apple.settings.bluetooth")
      print("BLENG_UI bars=\(bar.count) lists=\(lists.count) sidebar=\(identified(lists, "com.apple.settings.sidebar.collectionView").count) back=\(identified(settings.buttons, "BackButton").count) entry=\(entry.count) radio=\(identified(settings.switches, "BLUETOOTH").count) rows=\(permissionRows.count) stage=\(stage)")
      let ids = lists.allElementsBoundByIndex.map { $0.identifier }.filter { $0.hasPrefix("com.apple.settings") }
      print("BLENG_UI hostSwitch=\(settings.switches.matching(NSPredicate(format: "label == %@", hostName)).count) hostText=\(settings.staticTexts.matching(NSPredicate(format: "label == %@", hostName)).count) hostCells=\(settings.cells.containing(NSPredicate(format: "label == %@", hostName)).count) privacyTitle=\((try? hasTitle(privacy)) == true) bluetoothTitle=\((try? hasTitle(bluetooth)) == true)")
      let labels = ["Settings", "设置", "搜索", "Search", "取消", "Cancel", "返回", "Back"] + privacy + bluetooth
      let matches = labels.filter { settings.descendants(matching: .any).matching(NSPredicate(format: "label == %@", $0)).count > 0 }
      print("BLENG_UI lists=\(ids) known=\(matches) cells=\(settings.cells.count) buttons=\(settings.buttons.count) search=\(settings.searchFields.count) keyboard=\(settings.keyboards.count)")
      throw error
    }
    guard initial.on else { throw Failure.baselineNotOn }
    emit("initial-on")
    guard action == .cycleRadio || action == .cyclePermission else { return }

    // An OFF event can take effect even when its readback fails. Arm cleanup first.
    defer {
      do {
        try restore()
        emit("restored-on")
      } catch {
        XCTFail("Could not verify Settings restoration to ON. Check the device manually. \(error)")
      }
    }
    initial.toggle.tap()
    try waitForState(on: false)
    emit("observed-off")
    Thread.sleep(forTimeInterval: 4)
    guard try !readSwitch().on else { throw Failure.offNotHeld }
  }

  private func emit(_ stage: String) {
    print("BLENG_SETTING \(runID) \(action.rawValue) \(stage)")
  }

  private func restore() throws {
    // Reacquire after transitions. Never replay a tap or invert an already restored switch.
    let current: (toggle: XCUIElement, on: Bool)
    do {
      current = try readySwitch()
    } catch Failure.unavailableSwitch {
      try open()
      current = try readySwitch()
    }
    if !current.on { current.toggle.tap() }
    try waitForState(on: true)
  }

  private func readySwitch() throws -> (toggle: XCUIElement, on: Bool) {
    let deadline = ProcessInfo.processInfo.systemUptime + 10
    repeat {
      do {
        return try readSwitch()
      } catch Failure.unavailableSwitch {
        Thread.sleep(forTimeInterval: 0.2)
      }
    } while ProcessInfo.processInfo.systemUptime < deadline
    throw Failure.unavailableSwitch
  }

  private func waitForState(on: Bool) throws {
    let deadline = ProcessInfo.processInfo.systemUptime + 90
    repeat {
      // Settings can temporarily remove or disable the control during a transition.
      do {
        if try readSwitch().on == on { return }
      } catch Failure.unavailableSwitch {
        // Only an unavailable switch is transient. Never ignore an ambiguous match or alert.
      }
      Thread.sleep(forTimeInterval: 0.2)
    } while ProcessInfo.processInfo.systemUptime < deadline
    throw on ? Failure.restorationFailed : Failure.offNotObserved
  }

  private func requireForeground() throws {
    guard springboard.alerts.count == 0 else { throw Failure.interrupted }
    guard settings.state == .runningForeground else { throw Failure.unavailableSwitch }
    guard settings.alerts.count == 0, settings.sheets.count == 0 else { throw Failure.interrupted }
  }

  private func unique(_ query: XCUIElementQuery) throws -> XCUIElement? {
    switch query.count {
    case 0: return nil
    case 1: return query.element
    default: throw Failure.ambiguousControl
    }
  }

  private func identified(_ query: XCUIElementQuery, _ id: String) -> XCUIElementQuery {
    query.matching(NSPredicate(format: "identifier == %@", id))
  }

  private func readSwitch() throws -> (toggle: XCUIElement, on: Bool) {
    try requireForeground()
    let toggle: XCUIElement
    if isRadio {
      guard let row = try unique(identified(settings.cells, "BLUETOOTH")),
        let wrapper = try unique(identified(row.switches, "BLUETOOTH")),
        try unique(identified(settings.switches, "BLUETOOTH")) != nil,
        wrapper.isHittable, let child = try unique(wrapper.children(matching: .switch))
      else { throw Failure.unavailableSwitch }
      toggle = child
    } else {
      guard try hasTitle(bluetooth), let row = try unique(permissionRows),
        let control = try unique(row.switches.matching(NSPredicate(format: "label == %@", hostName)))
      else { throw Failure.unavailableSwitch }
      // Settings may expose a labelled wrapper around the actual binary control.
      let child = try unique(control.children(matching: .switch))
      guard row.switches.count == (child == nil ? 1 : 2) else { throw Failure.ambiguousControl }
      toggle = child ?? control
    }
    guard toggle.isEnabled, toggle.isHittable, let value = toggle.value as? String,
      value == "0" || value == "1"
    else { throw Failure.unavailableSwitch }
    return (toggle, value == "1")
  }

  private var permissionRows: XCUIElementQuery {
    settings.cells.containing(.switch, identifier: hostName)
  }

  private func hasTitle(_ titles: [String]) throws -> Bool {
    guard settings.navigationBars.count == 1 else { return false }
    let bar = settings.navigationBars.element
    return titles.contains(bar.label) || titles.contains(bar.identifier)
      || bar.staticTexts.matching(NSPredicate(format: "label IN %@", titles)).count > 0
  }

  private func open() throws {
    guard springboard.alerts.count == 0 else { throw Failure.interrupted }
    settings.activate()
    guard settings.wait(for: .runningForeground, timeout: 10) else { throw Failure.unsafeNavigation }
    try requireForeground()
    if isRadio && identified(settings.switches, "BLUETOOTH").count == 1 { return }
    if !isRadio && permissionRows.count == 1 && (try? hasTitle(bluetooth)) == true { return }
    if settings.navigationBars.count == 0 && settings.searchFields.count == 1 {
      let search = identified(settings.collectionViews, "com.apple.settings.applicationSearch.collectionView")
      guard try unique(search) != nil else { throw Failure.unsafeNavigation }
      let cancel = settings.buttons.matching(NSPredicate(format: "label IN %@ OR identifier IN %@", ["取消", "Cancel", "关闭", "Close", "取消搜索", "Cancel Search", "关闭搜索", "Close Search", "完成", "Done"], ["CancelButton", "CloseButton", "search.cancel", "com.apple.settings.search.cancel"]))
      if let exit = try unique(cancel), exit.isHittable {
        exit.tap()
      } else {
        let ids = settings.buttons.allElementsBoundByIndex.map { $0.identifier }.filter { $0.hasPrefix("com.apple.settings.") || $0.lowercased().contains("cancel") || $0.lowercased().contains("close") }
        print("BLENG_UI search-buttons=\(ids)")
        settings.searchFields.element.typeKey(.escape, modifierFlags: [])
      }
    }
    _ = settings.navigationBars.firstMatch.waitForExistence(timeout: 5)
    let sidebar = identified(settings.collectionViews, "com.apple.settings.sidebar.collectionView")
    for _ in 0..<8 {
      try requireForeground()
      guard let back = try unique(identified(settings.navigationBars.buttons, "BackButton")) else { break }
      guard back.isHittable, back.isEnabled else { throw Failure.unsafeNavigation }
      back.tap()
      Thread.sleep(forTimeInterval: 0.5)
    }
    guard let root = try unique(sidebar), root.isHittable else { throw Failure.unsafeNavigation }
    let radioEntry = identified(root.descendants(matching: .any), "com.apple.settings.bluetooth")
    let entry = try visible(radioEntry, scrolling: sidebar, towardTop: true)
    if isRadio {
      guard entry.isEnabled, entry.switches.count == 0 else { throw Failure.unsafeNavigation }
      entry.tap()
    } else {
      try enter(privacy, in: sidebar)
      try enter(bluetooth, in: settings.collectionViews)
      _ = try visible(permissionRows, scrolling: settings.collectionViews)
    }
  }

  private func enter(_ titles: [String], in lists: XCUIElementQuery) throws {
    guard let list = try unique(lists) else { throw Failure.unsafeNavigation }
    let label = NSPredicate(format: "label IN %@", titles)
    let row: XCUIElement
    if titles == bluetooth {
      guard try hasTitle(privacy) else { throw Failure.unsafeNavigation }
      let button = list.buttons.matching(label)
      let text = list.staticTexts.matching(label)
      let cell = list.cells.matching(label)
      var result: XCUIElement?
      for attempt in 0...7 {
        try requireForeground()
        let matches = [button, text, cell].filter { $0.count > 0 }
        if let match = matches.first, let item = try unique(match), item.isHittable {
          result = item
          break
        }
        if action == .inspectPermission {
          let ids = list.descendants(matching: .any).matching(NSPredicate(format: "identifier CONTAINS[c] 'bluetooth' OR label BEGINSWITH '蓝牙'"))
          print("BLENG_UI BT scroll=\(attempt) buttons=\(button.count) text=\(text.count) cells=\(cell.count) types=\(ids.allElementsBoundByIndex.map { $0.elementType.rawValue })")
        }
        if attempt == 0 { list.swipeDown() } else { list.swipeUp(velocity: .slow) }
        Thread.sleep(forTimeInterval: 0.4)
      }
      guard let found = result else { throw Failure.unsafeNavigation }
      row = found
    } else {
      row = try visible(list.staticTexts.matching(label), scrolling: lists)
    }
    guard row.switches.count == 0, row.isEnabled else { throw Failure.unsafeNavigation }
    row.tap()
    Thread.sleep(forTimeInterval: 0.6)
    for _ in 0..<20 {
      try requireForeground()
      if try hasTitle(titles) { return }
      Thread.sleep(forTimeInterval: 0.25)
    }
    throw Failure.unsafeNavigation
  }

  private func visible(
    _ query: XCUIElementQuery, scrolling lists: XCUIElementQuery, towardTop: Bool = false
  ) throws -> XCUIElement {
    for attempt in 0...6 {
      try requireForeground()
      if let item = try unique(query), item.isHittable { return item }

      guard attempt < 6, let list = try unique(lists), list.isHittable else { break }
      if towardTop { list.swipeDown() } else { list.swipeUp() }
      Thread.sleep(forTimeInterval: 0.5)
    }
    throw Failure.unsafeNavigation
  }
}
