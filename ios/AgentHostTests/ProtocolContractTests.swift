import Foundation
import XCTest
@testable import AgentHost

/// Verifies that Swift's hand-maintained protocol models and constants stay in
/// lockstep with `crates/proto` by decoding `Fixtures/ios_contract.json`, which
/// is generated and asserted by `crates/proto/tests/contract_fixtures.rs`.
final class ProtocolContractTests: XCTestCase {

    private struct ContractFixture: Decodable {
        let constants: Constants
        let models: Models

        struct Constants: Decodable {
            let protocolVersion: UInt32
            let errorConfirmationRequired: Int64
            let maxSessionTitle: Int
            let maxAttachments: Int
            let maxUploadBytes: Int64
            let maxNoteText: Int
            let briefSlug: String
            let maxBriefText: Int
            let maxTopicText: Int
            let maxPageTitle: Int
            let maxPageSummary: Int
            let maxTopicsPerWorkspace: Int
            let consolidateThreshold: Int
            let maxLoginCode: Int
            let maxAutomationPrompt: Int
            let methods: [String: String]
            let notifications: [String: String]
            let eventTypes: [String: String]
            let sessionStates: [String: String]

            enum CodingKeys: String, CodingKey {
                case protocolVersion = "protocol_version"
                case errorConfirmationRequired = "error_confirmation_required"
                case maxSessionTitle = "max_session_title"
                case maxAttachments = "max_attachments"
                case maxUploadBytes = "max_upload_bytes"
                case maxNoteText = "max_note_text"
                case briefSlug = "brief_slug"
                case maxBriefText = "max_brief_text"
                case maxTopicText = "max_topic_text"
                case maxPageTitle = "max_page_title"
                case maxPageSummary = "max_page_summary"
                case maxTopicsPerWorkspace = "max_topics_per_workspace"
                case consolidateThreshold = "consolidate_threshold"
                case maxLoginCode = "max_login_code"
                case maxAutomationPrompt = "max_automation_prompt"
                case methods, notifications
                case eventTypes = "event_types"
                case sessionStates = "session_states"
            }
        }

        struct Models: Decodable {
            let hostInfo: HostInfoModel
            let hostUpdateStatus: HostUpdateStatusModel
            let workspace: WorkspaceInfo
            let session: SessionInfo
            let event: HostEvent
            let sessionDelta: SessionDeltaModel
            let connector: ConnectorInfo
            let pendingApproval: PendingApprovalModel
            let device: DeviceModel
            let promptResult: PromptResultModel
            let attachment: AttachmentInfo
            let agentFile: JSONValue
            let attachmentReadResult: AttachmentReadResult
            let subscribeResult: SubscribeResultModel
            let sideAskResult: SideAskResultModel
            let forkPreview: SessionForkPreviewModel
            let editPreview: SessionEditPreviewModel
            let projectBrowse: ProjectBrowseInfo
            let agentLogin: AgentLoginModel
            let automation: AutomationModel
            let automationWebhook: AutomationModel
            let automationRun: AutomationRunModel
            let automationChanged: AutomationChangedModel
            let scheduleCheck: ScheduleCheckModel
            let memoryPage: MemoryPageModel
            let memoryPagesResult: MemoryPagesResultModel
            let memoryRevision: MemoryRevisionModel
            let memoryPageSaveResult: MemoryPageSaveResultModel
            let memoryConsolidateResult: MemoryConsolidateResultModel
            let memoryChanged: MemoryChangedModel
            let note: NoteModel
            let noteChanged: NoteChangedModel
            let pushStatus: PushStatusModel
            let pushTestResult: PushTestResultModel
            let screenStatus: ScreenStatusModel
            let screenStartResult: ScreenStartResultModel
            let usageQuotasReport: UsageQuotasReportModel
            let reviewPin: ReviewPinModel
            let reviewPinChanged: ReviewPinChangedModel
            let messagePin: MessagePinModel
            let messagePinChanged: MessagePinChangedModel
            let agentDecision: AgentDecisionModel
            let decisionChanged: DecisionChangedModel

            enum CodingKeys: String, CodingKey {
                case hostInfo = "host_info"
                case hostUpdateStatus = "host_update_status"
                case workspace, session, event
                case sessionDelta = "session_delta"
                case connector
                case pendingApproval = "pending_approval"
                case device
                case promptResult = "prompt_result"
                case attachment
                case agentFile = "agent_file"
                case attachmentReadResult = "attachment_read_result"
                case subscribeResult = "subscribe_result"
                case sideAskResult = "side_ask_result"
                case forkPreview = "fork_preview"
                case editPreview = "edit_preview"
                case projectBrowse = "project_browse"
                case agentLogin = "agent_login"
                case automation
                case automationWebhook = "automation_webhook"
                case automationRun = "automation_run"
                case automationChanged = "automation_changed"
                case scheduleCheck = "schedule_check"
                case memoryPage = "memory_page"
                case memoryPagesResult = "memory_pages_result"
                case memoryRevision = "memory_revision"
                case memoryPageSaveResult = "memory_page_save_result"
                case memoryConsolidateResult = "memory_consolidate_result"
                case memoryChanged = "memory_changed"
                case note
                case noteChanged = "note_changed"
                case pushStatus = "push_status"
                case pushTestResult = "push_test_result"
                case screenStatus = "screen_status"
                case screenStartResult = "screen_start_result"
                case usageQuotasReport = "usage_quotas_report"
                case reviewPin = "review_pin"
                case reviewPinChanged = "review_pin_changed"
                case messagePin = "message_pin"
                case messagePinChanged = "message_pin_changed"
                case agentDecision = "agent_decision"
                case decisionChanged = "decision_changed"
            }
        }
    }

    private func loadFixture() throws -> ContractFixture {
        let bundle = Bundle(for: Self.self)
        let url = bundle.url(forResource: "ios_contract", withExtension: "json")
            ?? bundle.url(forResource: "ios_contract", withExtension: "json", subdirectory: "Fixtures")
        let fixtureURL = try XCTUnwrap(url, "ios_contract.json missing from AgentHostTests bundle")
        let data = try Data(contentsOf: fixtureURL)
        return try JSONDecoder().decode(ContractFixture.self, from: data)
    }

    func testModelsDecodeFromRustContractFixture() throws {
        let fixture = try loadFixture()
        let m = fixture.models

        XCTAssertEqual(m.hostInfo.hostId, "host_1")
        XCTAssertEqual(m.hostInfo.protocolVersion, fixture.constants.protocolVersion)
        XCTAssertEqual(m.hostUpdateStatus.currentVersion, "0.1.0")
        XCTAssertEqual(m.hostUpdateStatus.latestVersion, "0.2.0")
        XCTAssertEqual(m.hostUpdateStatus.updateAvailable, true)
        XCTAssertEqual(m.hostUpdateStatus.phase, .downloading)
        XCTAssertEqual(m.hostUpdateStatus.progress?.downloadedBytes, 5_000_000)
        XCTAssertEqual(m.hostUpdateStatus.activeSessions, 2)
        XCTAssertEqual(m.hostUpdateStatus.toolsRevision, 1)
        XCTAssertEqual(m.hostInfo.agents.first?.agent, "claude")
        XCTAssertEqual(m.workspace.workspaceId, "ws_1")
        XCTAssertEqual(m.session.sessionId, "ses_1")
        XCTAssertEqual(m.session.approvalMode, .askLess)
        XCTAssertEqual(m.session.pullRequest?.number, 42)
        XCTAssertEqual(m.session.commands?.first?.name, "review")
        XCTAssertEqual(m.session.forkedFrom?.sessionId, "ses_0")
        XCTAssertEqual(m.session.forkedFrom?.title, "Original task")
        XCTAssertEqual(m.event.type, EventKind.prompt)
        XCTAssertEqual(m.sessionDelta.sideId, "side_1")
        XCTAssertEqual(m.connector.connectorId, "conn_1")
        XCTAssertEqual(m.pendingApproval.approvalId, "apr_1")
        XCTAssertEqual(m.device.deviceId, "dev_1")
        XCTAssertEqual(m.promptResult.seq, 5)
        XCTAssertEqual(m.attachment.attachmentId, "att_1")

        let file = try XCTUnwrap(AgentFileInfo(payload: m.agentFile))
        XCTAssertEqual(file.kind, .recording)
        XCTAssertEqual(file.attachment.attachmentId, "att_2")
        XCTAssertEqual(file.poster?.attachmentId, "att_1")
        XCTAssertEqual(file.durationMs, 12_500)

        XCTAssertEqual(m.attachmentReadResult.name, "screenshot.png")
        XCTAssertEqual(m.subscribeResult.subscriptionId, "sub_1")
        XCTAssertEqual(m.sideAskResult.sideId, "side_1")
        XCTAssertEqual(m.forkPreview.hasWorktree, true)
        XCTAssertEqual(m.forkPreview.uncommittedFiles, 2)
        XCTAssertEqual(m.forkPreview.untrackedFiles, 1)
        XCTAssertEqual(m.forkPreview.hasCheckpoint, true)
        XCTAssertEqual(m.editPreview.canEdit, true)
        XCTAssertEqual(m.editPreview.hasCheckpoint, true)
        XCTAssertEqual(m.editPreview.filesChanged, true)
        XCTAssertEqual(m.editPreview.changedFiles, 3)
        XCTAssertEqual(m.projectBrowse.folders.first?.name, "AgentOS")
        XCTAssertEqual(m.agentLogin.wantsKey, true)
        XCTAssertEqual(m.automation.automationId, "auto_1")
        XCTAssertEqual(m.automation.check?.command, "gh run list --limit 1")
        XCTAssertEqual(m.automation.checkStatus?.quietCount, 3)
        XCTAssertEqual(m.automationWebhook.automationId, "auto_2")
        XCTAssertEqual(m.automationRun.outcome, RunOutcomeName.succeeded)
        XCTAssertEqual(m.automationChanged.automationId, "auto_1")
        XCTAssertEqual(m.scheduleCheck.text, "Weekdays at 09:00")
        XCTAssertEqual(m.memoryPage.isBrief, true)
        XCTAssertEqual(m.memoryPagesResult.topics.first?.slug, "testing-ci")
        XCTAssertEqual(m.memoryRevision.actor, .consolidation)
        XCTAssertEqual(m.memoryPageSaveResult.page.slug, "testing-ci")
        XCTAssertEqual(m.memoryConsolidateResult.started, true)
        XCTAssertEqual(m.memoryChanged.revisionId, "mrev_1")
        XCTAssertEqual(m.note.noteId, "note_1")
        XCTAssertEqual(m.noteChanged.noteId, "note_1")
        XCTAssertEqual(m.pushStatus.viaRelay, true)
        XCTAssertEqual(m.pushTestResult.sent, 1)
        XCTAssertEqual(m.screenStatus.outputs?.first?.name, "DP-1")
        XCTAssertEqual(m.screenStartResult.ticket, "tkt_123")
        XCTAssertEqual(m.usageQuotasReport.providers.first?.id, "claude")
        XCTAssertEqual(m.usageQuotasReport.providers.first?.source, .live)
        XCTAssertEqual(m.usageQuotasReport.providers.first?.refreshing, false)
        XCTAssertEqual(m.usageQuotasReport.providers.first?.needsSignIn, false)
        XCTAssertEqual(m.usageQuotasReport.providers.first?.windows.count, 2)
        XCTAssertEqual(m.usageQuotasReport.providers.first?.credits?.usedUsd, 12.5)
        XCTAssertEqual(m.usageQuotasReport.providers.first?.local.dailyTokens, 120_000)
        XCTAssertEqual(m.reviewPin.pinId, "pin_1")
        XCTAssertEqual(m.reviewPin.status, .queued)
        XCTAssertEqual(m.reviewPinChanged.pinId, "pin_1")
        XCTAssertEqual(m.messagePin.pinId, "mpin_1")
        XCTAssertEqual(m.messagePin.eventSeq, 12)
        XCTAssertEqual(m.messagePin.blockAnchor, "section:0")
        XCTAssertEqual(m.messagePin.kind, .section)
        XCTAssertEqual(m.messagePinChanged.pinId, "mpin_1")
        XCTAssertEqual(m.agentDecision.decisionId, "dec_1")
        XCTAssertEqual(m.agentDecision.options.count, 2)
        XCTAssertEqual(m.agentDecision.allowOther, true)
        XCTAssertEqual(m.agentDecision.questions?.count, 1)
        XCTAssertEqual(m.decisionChanged.decisionId, "dec_1")
    }

    func testConstantsMatchRustProto() throws {
        let c = try loadFixture().constants

        XCTAssertEqual(RPC.errorConfirmationRequired, c.errorConfirmationRequired)
        XCTAssertEqual(RPC.maxSessionTitle, c.maxSessionTitle)
        XCTAssertEqual(RPC.maxAttachments, c.maxAttachments)
        XCTAssertEqual(RPC.maxUploadBytes, c.maxUploadBytes)
        XCTAssertEqual(RPC.maxNoteText, c.maxNoteText)
        XCTAssertEqual(RPC.briefSlug, c.briefSlug)
        XCTAssertEqual(RPC.maxBriefText, c.maxBriefText)
        XCTAssertEqual(RPC.maxTopicText, c.maxTopicText)
        XCTAssertEqual(RPC.maxPageTitle, c.maxPageTitle)
        XCTAssertEqual(RPC.maxPageSummary, c.maxPageSummary)
        XCTAssertEqual(RPC.maxTopicsPerWorkspace, c.maxTopicsPerWorkspace)
        XCTAssertEqual(RPC.consolidateThreshold, c.consolidateThreshold)
        XCTAssertEqual(RPC.maxLoginCode, c.maxLoginCode)
        XCTAssertEqual(RPC.maxAutomationPrompt, c.maxAutomationPrompt)

        let expectedMethods: [String: String] = [
            "host_info": RPC.hostInfo,
            "workspace_list": RPC.workspaceList,
            "workspace_set_default_agent": RPC.workspaceSetDefaultAgent,
            "session_list": RPC.sessionList,
            "session_get": RPC.sessionGet,
            "session_create": RPC.sessionCreate,
            "session_prompt": RPC.sessionPrompt,
            "session_cancel": RPC.sessionCancel,
            "session_prompt_remove": RPC.sessionPromptRemove,
            "session_queue_resume": RPC.sessionQueueResume,
            "session_end": RPC.sessionEnd,
            "session_archive": RPC.sessionArchive,
            "session_unarchive": RPC.sessionUnarchive,
            "session_resume": RPC.sessionResume,
            "session_handoff": RPC.sessionHandoff,
            "session_rename": RPC.sessionRename,
            "session_set_config": RPC.sessionSetConfig,
            "session_side_ask": RPC.sessionSideAsk,
            "session_fork": RPC.sessionFork,
            "session_fork_preview": RPC.sessionForkPreview,
            "session_edit_preview": RPC.sessionEditPreview,
            "session_edit_prompt": RPC.sessionEditPrompt,
            "session_set_approval_mode": RPC.sessionSetApprovalMode,
            "session_allow_host": RPC.sessionAllowHost,
            "connector_list": RPC.connectorList,
            "events_subscribe": RPC.eventsSubscribe,
            "events_unsubscribe": RPC.eventsUnsubscribe,
            "approval_list": RPC.approvalList,
            "approval_respond": RPC.approvalRespond,
            "device_list": RPC.deviceList,
            "project_browse": RPC.projectBrowse,
            "project_create": RPC.projectCreate,
            "attachment_read": RPC.attachmentRead,
            "agent_login_start": RPC.agentLoginStart,
            "agent_login_code": RPC.agentLoginCode,
            "agent_login_cancel": RPC.agentLoginCancel,
            "automation_list": RPC.automationList,
            "automation_get": RPC.automationGet,
            "automation_create": RPC.automationCreate,
            "automation_update": RPC.automationUpdate,
            "automation_delete": RPC.automationDelete,
            "automation_run_now": RPC.automationRunNow,
            "automation_runs": RPC.automationRuns,
            "automation_check_schedule": RPC.automationCheckSchedule,
            "memory_pages": RPC.memoryPages,
            "memory_page_save": RPC.memoryPageSave,
            "memory_page_delete": RPC.memoryPageDelete,
            "memory_revisions": RPC.memoryRevisions,
            "memory_revert": RPC.memoryRevert,
            "memory_consolidate": RPC.memoryConsolidate,
            "note_list": RPC.noteList,
            "note_create": RPC.noteCreate,
            "note_update": RPC.noteUpdate,
            "note_delete": RPC.noteDelete,
            "review_pin_list": RPC.reviewPinList,
            "review_pin_add": RPC.reviewPinAdd,
            "review_pin_update": RPC.reviewPinUpdate,
            "review_pin_remove": RPC.reviewPinRemove,
            "review_pin_apply": RPC.reviewPinApply,
            "message_pin_list": RPC.messagePinList,
            "message_pin_add": RPC.messagePinAdd,
            "message_pin_update": RPC.messagePinUpdate,
            "message_pin_remove": RPC.messagePinRemove,
            "decision_list": RPC.decisionList,
            "decision_answer": RPC.decisionAnswer,
            "push_status": RPC.pushStatus,
            "push_set_key": RPC.pushSetKey,
            "push_register": RPC.pushRegister,
            "push_unregister": RPC.pushUnregister,
            "push_set_prefs": RPC.pushSetPrefs,
            "push_test": RPC.pushTest,
            "screen_status": RPC.screenStatus,
            "screen_start": RPC.screenStart,
            "screen_stop": RPC.screenStop,
            "usage_quotas": RPC.usageQuotas,
            "host_update_status": RPC.hostUpdateStatus,
            "host_update_check": RPC.hostUpdateCheck,
            "host_update_apply": RPC.hostUpdateApply,
        ]
        XCTAssertEqual(expectedMethods, c.methods)

        let expectedNotifications: [String: String] = [
            "event": RPC.nEvent,
            "session_delta": RPC.nSessionDelta,
            "session_changed": RPC.nSessionChanged,
            "device_revoked": RPC.nDeviceRevoked,
            "agent_login_changed": RPC.nAgentLoginChanged,
            "automation_changed": RPC.nAutomationChanged,
            "memory_changed": RPC.nMemoryChanged,
            "note_changed": RPC.nNoteChanged,
            "screen_changed": RPC.nScreenChanged,
            "usage_quota_changed": RPC.nUsageQuotaChanged,
            "review_pin_changed": RPC.nReviewPinChanged,
            "message_pin_changed": RPC.nMessagePinChanged,
            "decision_changed": RPC.nDecisionChanged,
            "host_update_changed": RPC.nHostUpdateChanged,
        ]
        XCTAssertEqual(expectedNotifications, c.notifications)

        let expectedEvents: [String: String] = [
            "session_state": EventKind.sessionState,
            "prompt": EventKind.prompt,
            "agent_message": EventKind.agentMessage,
            "agent_thought": EventKind.agentThought,
            "tool_call": EventKind.toolCall,
            "tool_result": EventKind.toolResult,
            "approval_requested": EventKind.approvalRequested,
            "approval_resolved": EventKind.approvalResolved,
            "net_denied": EventKind.netDenied,
            "turn_end": EventKind.turnEnd,
            "side_question": EventKind.sideQuestion,
            "side_message": EventKind.sideMessage,
            "side_end": EventKind.sideEnd,
            "subagent_message": EventKind.subagentMessage,
            "agent_file": EventKind.agentFile,
            "prompt_dropped": EventKind.promptDropped,
            "session_cursor": EventKind.sessionCursor,
            "session_rewound": EventKind.sessionRewound,
            "agent_changed": EventKind.agentChanged,
            "decision_requested": EventKind.decisionRequested,
            "decision_resolved": EventKind.decisionResolved,
            "review_pin_applied": EventKind.reviewPinApplied,
        ]
        XCTAssertEqual(expectedEvents, c.eventTypes)

        let expectedStates: [String: String] = [
            "created": SessionStateName.created,
            "starting": SessionStateName.starting,
            "idle": SessionStateName.idle,
            "running": SessionStateName.running,
            "waiting_approval": SessionStateName.waitingApproval,
            "ended": SessionStateName.ended,
            "failed": SessionStateName.failed,
        ]
        XCTAssertEqual(expectedStates, c.sessionStates)
    }
}
