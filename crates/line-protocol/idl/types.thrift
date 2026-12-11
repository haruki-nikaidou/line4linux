// line4linux curated Thrift IDL subset: types (structs, exceptions, enums).
//
// Our own file (owner decision 2026-12-08, docs/src/prepare/line-api.md §7.3), not a copy of an
// upstream IDL file. Each definition names the upstream source of its field ids, types and name
// in a provenance comment pinned to a commit. Field ids and types follow linejs
// `packages/types/thrift.ts` (synced from the LINE Android APK); readable names come from
// `resources/line/chrline.thrift`; login structs come from CHRLINE-Thrift and line-rs.
// Obfuscated linejs names map to the names used here through `renames.txt`.
//
// The excerpts keep their upstream licences (hard rule 2); full notices are in `NOTICE`:
// - linejs @ d97c818462528db0cee6bd93997fcf519cedbf6c (https://github.com/evex-dev/linejs):
//   Copyright (c) 2024-2026 Evex Developers, MIT License. Its `resources/line/chrline.thrift`
//   originates from CHRLINE: Copyright (c) 2021, DeachSword, BSD 3-Clause License.
// - CHRLINE-Thrift @ 49aed159e08d8db368add63fddc6c63562187068 (https://github.com/DeachSword/CHRLINE-Thrift):
//   DeachSword, Apache License 2.0. Changed: excerpts only, `required` qualifiers dropped.
// - line-rs @ 884203cb747193d83b476460a7a3a5e611f197bb (https://github.com/softnetics/line-rs):
//   Copyright (c) 2024-2026 Evex Developers, Copyright (c) 2026 Softnetics Company Limited, MIT License.
//
// Read by the lenient parser in `build/idl.rs`. Every field becomes `Option<T>` in Rust.

// ---- Service exceptions ----

// Fields: linejs thrift.ts `TalkException` L3333-L3350 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L3333-L3350).
exception TalkException {
    1: ErrorCode code;
    2: string reason;
    3: map<string, string> parameterMap;
}

// Fields: linejs thrift.ts `SecondaryQrCodeException` L3243-L3254 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L3243-L3254).
exception SecondaryQrCodeException {
    1: SecondaryQrCodeErrorCode code;
    2: string alertMessage;
}

// Fields: linejs thrift.ts `AccessTokenRefreshException` L2805-L2816 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L2805-L2816).
exception AccessTokenRefreshException {
    1: AccessTokenRefreshErrorCode errorCode;
    2: i64 reasonCode;
}

// Fields: linejs thrift.ts `ShopException` L3280-L3297 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L3280-L3297).
exception ShopException {
    1: ShopErrorCode code;
    2: string reason;
    3: map<string, string> parameterMap;
}

// ---- Login (SecondaryQrCodeLoginService, docs/src/prepare/line-api.md §3.2) ----

// Name and fields: line-rs resources/line.thrift L18225-L18235 (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift#L18225-L18235);
// request shape also in linejs login/mod.ts L728-L736 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L728-L736).
struct CreatePinCodeRequest {
    1: string authSessionId;
}

// Name and fields: line-rs resources/line.thrift L18233-L18235 (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift#L18233-L18235).
struct CreatePinCodeResponse {
    1: string pinCode;
}

// Request shape: linejs login/mod.ts L833-L841 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L833-L841);
// name: line-rs resources/line.thrift L18246-L18248 (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift#L18246-L18248).
struct CreateQrCodeRequest {
    1: string authSessionId;
}

// Name and fields: CHRLINE-Thrift subs/SecondaryQrCodeLoginService/ttypes.thrift L1-L6
// (https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/SecondaryQrCodeLoginService/ttypes.thrift#L1-L6).
struct CreateQrCodeForSecureResponse {
    1: string callbackUrl;
    2: i32 longPollingMaxCount;
    3: i32 longPollingIntervalSec;
    4: string nonce;
}

// Result of `createSession`: linejs reads field 1 as the auth session id
// (login/mod.ts L248-L310, https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L248-L310). Name: ours.
struct CreateQrSessionResponse {
    1: string authSessionId;
}

// Name and fields: line-rs resources/line.thrift L20139-L20142 (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift#L20139-L20142);
// request shape also in linejs login/mod.ts L709-L726 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L709-L726).
struct VerifyCertificateRequest {
    1: string authSessionId;
    2: string certificate;
}

// Name: line-rs resources/line.thrift L20148-L20150 (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift#L20148-L20150). Empty.
struct VerifyCertificateResponse {
}

// Name and fields: line-rs resources/line.thrift L18177-L18179 (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift#L18177-L18179).
struct CheckQrCodeVerifiedRequest {
    1: string authSessionId;
}

// Name: line-rs resources/line.thrift L18185-L18187 (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift#L18185-L18187). Empty.
struct CheckQrCodeVerifiedResponse {
}

// Name and fields: line-rs resources/line.thrift L18160-L18162 (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift#L18160-L18162).
struct CheckPinCodeVerifiedRequest {
    1: string authSessionId;
}

// Name: line-rs resources/line.thrift L18168-L18170 (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift#L18168-L18170). Empty.
struct CheckPinCodeVerifiedResponse {
}

// Fields: linejs login/mod.ts L843-L881 comment and request (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L843-L881);
// name: line-rs resources/line.thrift L19674-L19680 (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift#L19674-L19680).
struct QrCodeLoginV2ForSecureRequest {
    1: string authSessionId;
    2: string systemName;
    3: string modelName;
    4: bool autoLoginIsRequired;
    5: string nonce;
}

// Name and fields: CHRLINE-Thrift subs/SecondaryQrCodeLoginService/ttypes.thrift L24-L31
// (https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/SecondaryQrCodeLoginService/ttypes.thrift#L24-L31). Field 10 is `metaData`, not 6
// (docs/src/prepare/line-api.md §3.2).
struct QrCodeLoginV2Response {
    1: string certificate;
    2: string accessTokenV2;
    3: TokenV3IssueResult tokenV3IssueResult;
    4: string mid;
    9: i64 lastBindTimestamp;
    10: map<string, string> metaData;
}

// Fields: linejs thrift.ts `TokenV3IssueResult` L25042-L25073 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L25042-L25073).
struct TokenV3IssueResult {
    1: string accessToken;
    2: string refreshToken;
    3: i64 durationUntilRefreshInSec;
    4: RefreshApiRetryPolicy refreshApiRetryPolicy;
    5: string loginSessionId;
    6: i64 tokenIssueTimeEpochSec;
}

// Fields: linejs thrift.ts `RefreshApiRetryPolicy` L19001-L19022 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L19001-L19022).
struct RefreshApiRetryPolicy {
    1: i64 initialDelayInMillis;
    2: i64 maxDelayInMillis;
    3: double multiplier;
    4: double jitterRate;
}

// ---- Token refresh (docs/src/prepare/line-api.md §3.6) ----

// Fields: linejs thrift.ts `RefreshAccessTokenRequest` L18967-L18973 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18967-L18973).
struct RefreshAccessTokenRequest {
    1: string refreshToken;
}

// Fields: linejs thrift.ts `RefreshAccessTokenResponse` L18974-L19000 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18974-L19000).
struct RefreshAccessTokenResponse {
    1: string accessToken;
    2: i64 durationUntilRefreshInSec;
    3: RetryPolicy retryPolicy;
    4: i64 tokenIssueTimeEpochSec;
    5: string refreshToken;
}

// Fields: linejs thrift.ts `RetryPolicy` L19868-L19889 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L19868-L19889).
struct RetryPolicy {
    1: i64 initialDelayInMillis;
    2: i64 maxDelayInMillis;
    3: double multiplier;
    4: double jitterRate;
}

// Fields: linejs thrift.ts `ReportRefreshedAccessTokenRequest` L19514-L19520 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L19514-L19520).
struct ReportRefreshedAccessTokenRequest {
    1: string accessToken;
}

// Fields: linejs thrift.ts `P70_k` L16432-L16432 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16432-L16432).
// Name: ours (no readable upstream name).
struct ReportRefreshedAccessTokenResponse {
}

// ---- Sync (docs/src/prepare/line-api.md §4.7, §5.7) ----

// Fields: linejs thrift.ts `SyncRequest` L24529-L24561 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L24529-L24561).
struct SyncRequest {
    1: i64 lastRevision;
    2: i32 count;
    3: i64 lastGlobalRevision;
    4: i64 lastIndividualRevision;
    5: FullSyncRequestReason fullSyncRequestReason;
    6: map<i32, i64> lastPartialFullSyncs;
}

// Fields: linejs thrift.ts `Pb1_X7` L17172-L17188 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L17172-L17188).
// Name: chrline.thrift `SyncResponse` L7583-L7587 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7583-L7587).
struct SyncResponse {
    1: OperationResponse operationResponse;
    2: FullSyncResponse fullSyncResponse;
    3: PartialFullSyncResponse partialFullSyncResponse;
}

// Fields: linejs thrift.ts `OperationResponse` L16388-L16409 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16388-L16409).
struct OperationResponse {
    1: list<Operation> operations;
    2: bool hasMoreOps;
    3: TGlobalEvents globalEvents;
    4: TIndividualEvents individualEvents;
}

// Fields: linejs thrift.ts `FullSyncResponse` L8782-L8793 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L8782-L8793).
// Field 1 `reasons` typed `set<SyncTriggerReason>` as in chrline.thrift (same wire type as thrift.ts `set<i32>`).
struct FullSyncResponse {
    1: set<SyncTriggerReason> reasons;
    2: i64 nextRevision;
}

// Fields: linejs thrift.ts `PartialFullSyncResponse` L16547-L16554 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16547-L16554).
// Field 1 `targetCategories` typed `map<SyncCategories, i64>` as in chrline.thrift (same wire type as thrift.ts `map<i32, i64>`).
struct PartialFullSyncResponse {
    1: map<SyncCategories, i64> targetCategories;
}

// Fields: linejs thrift.ts `TGlobalEvents` L24586-L24598 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L24586-L24598).
// Field 1 `events` typed `map<GlobalEventType, GlobalEvent>` as in chrline.thrift (same wire type as thrift.ts `map<i32, GlobalEvent>`).
struct TGlobalEvents {
    1: map<GlobalEventType, GlobalEvent> events;
    2: i64 lastRevision;
}

// Fields: linejs thrift.ts `TIndividualEvents` L24599-L24610 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L24599-L24610).
// Field 1 `events` typed `set<NotificationStatus>` as in chrline.thrift (same wire type as thrift.ts `set<i32>`).
struct TIndividualEvents {
    1: set<NotificationStatus> events;
    2: i64 lastRevision;
}

// Fields: linejs thrift.ts `GlobalEvent` L12179-L12205 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L12179-L12205).
struct GlobalEvent {
    1: GlobalEventType type;
    2: i32 minDelayInMinutes;
    3: i32 maxDelayInMinutes;
    4: i64 createTimeMillis;
    5: bool maxDelayHardLimit;
}

// Fields: linejs thrift.ts `Pb1_C13154r6` L16865-L16916 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16865-L16916).
// Name: chrline.thrift `Operation` L7052-L7063 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7052-L7063).
struct Operation {
    1: i64 revision;
    2: i64 createdTime;
    3: OpType type;
    4: i32 reqSeq;
    5: string checksum;
    7: OpStatus status;
    10: string param1;
    11: string param2;
    12: string param3;
    20: Message message;
}

// ---- Messages (docs/src/prepare/line-api.md §4.4, §5.2) ----

// Fields: linejs thrift.ts `Message` L15120-L15228 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L15120-L15228).
// Field 17 `contentPreview` `binary`: binary as in chrline.thrift (previews may not be UTF-8).
struct Message {
    1: string from;
    2: string to;
    3: MIDType toType;
    4: string id;
    5: i64 createdTime;
    6: i64 deliveredTime;
    10: string text;
    11: Location location;
    14: bool hasContent;
    15: ContentType contentType;
    17: binary contentPreview;
    18: map<string, string> contentMetadata;
    19: byte sessionId;
    20: list<binary> chunks;
    21: string relatedMessageId;
    22: MessageRelationType messageRelationType;
    23: i32 readCount;
    24: ServiceCode relatedMessageServiceCode;
    25: AppExtensionType appExtensionType;
    27: list<Reaction> reactions;
    28: i64 updatedTime;
}

// Fields: linejs thrift.ts `Location` L14776-L14822 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L14776-L14822).
struct Location {
    1: string title;
    2: string address;
    3: double latitude;
    4: double longitude;
    5: string phone;
    6: string categoryId;
    7: PlaceSearchProvider provider;
    8: GeolocationAccuracy accuracy;
    9: double altitudeMeters;
}

// Fields: linejs thrift.ts `GeolocationAccuracy` L8843-L8874 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L8843-L8874).
struct GeolocationAccuracy {
    1: double radiusMeters;
    2: double radiusConfidence;
    3: double altitudeAccuracy;
    4: double velocityAccuracy;
    5: double bearingAccuracy;
    6: GeolocationAccuracyMode accuracyMode;
}

// Fields: linejs thrift.ts `Reaction` L18919-L18935 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18919-L18935).
struct Reaction {
    1: string fromUserMid;
    2: i64 atMillis;
    3: ReactionType reactionType;
}

// Fields: linejs thrift.ts `ReactionType` L18936-L18942 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18936-L18942).
struct ReactionType {
    1: MessageReactionType predefinedReactionType;
}

// Fields: linejs thrift.ts `ReactRequest` L18863-L18879 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18863-L18879).
struct ReactRequest {
    1: i32 reqSeq;
    2: i64 messageId;
    3: ReactionType reactionType;
}

// Fields: linejs thrift.ts `CancelReactionRequest` L5736-L5747 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L5736-L5747).
struct CancelReactionRequest {
    1: i32 reqSeq;
    2: i64 messageId;
}

// Fields: linejs thrift.ts `MessageBoxListRequest` L15241-L15282 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L15241-L15282).
struct MessageBoxListRequest {
    1: string minChatId;
    2: string maxChatId;
    3: bool activeOnly;
    4: i32 messageBoxCountLimit;
    5: bool withUnreadCount;
    6: i32 lastMessagesPerMessageBoxCount;
    7: bool unreadOnly;
    8: i64 lastOpRevision;
}

// Fields: linejs thrift.ts `MessageBoxList` L15229-L15240 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L15229-L15240).
struct MessageBoxList {
    1: list<ExtendedMessageBox> messageBoxes;
    2: bool hasNext;
}

// Fields: linejs thrift.ts `ExtendedMessageBox` L8056-L8102 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L8056-L8102).
struct ExtendedMessageBox {
    1: string id;
    2: MIDType midType;
    4: MessageBoxV2MessageId lastDeliveredMessageId;
    5: i64 lastSeenMessageId;
    6: i64 unreadCount;
    7: list<Message> lastMessages;
    8: i64 lastRemovedMessageId;
    9: i64 lastRemovedTime;
    10: i64 hiddenAtMessageId;
}

// Fields: linejs thrift.ts `MessageBoxV2MessageId` L15283-L15294 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L15283-L15294).
struct MessageBoxV2MessageId {
    1: i64 deliveredTime;
    2: i64 messageId;
}

// Fields: linejs thrift.ts `GetPreviousMessagesV2Request` L10843-L10874 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L10843-L10874).
struct GetPreviousMessagesV2Request {
    1: string messageBoxId;
    2: MessageBoxV2MessageId endMessageId;
    3: i32 messagesCount;
    4: bool withReadCount;
    5: bool receivedOnly;
    6: i64 lastOpRevision;
}

// Fields: linejs thrift.ts `TMessageReadRange` L24611-L24623 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L24611-L24623).
// Field 2 `ranges` `map<string, list<TMessageReadRangeEntry>>`: thrift.ts points at the unresolved type `th`; element type from chrline.thrift.
struct TMessageReadRange {
    1: string chatId;
    2: map<string, list<TMessageReadRangeEntry>> ranges;
}

// Fields: linejs thrift.ts `TMessageReadRangeEntry` L24624-L24645 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L24624-L24645).
struct TMessageReadRangeEntry {
    1: i64 startMessageId;
    2: i64 endMessageId;
    3: i64 startTime;
    4: i64 endTime;
}

// Fields: linejs thrift.ts `DetermineMediaMessageFlowRequest` L7719-L7725 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7719-L7725).
struct DetermineMediaMessageFlowRequest {
    1: string chatMid;
}

// Fields: linejs thrift.ts `DetermineMediaMessageFlowResponse` L7726-L7738 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7726-L7738).
// Field 1 `flowMap` typed `map<ContentType, MediaMessageFlow>` as in chrline.thrift (same wire type as thrift.ts `map<i32, i32>`).
struct DetermineMediaMessageFlowResponse {
    1: map<ContentType, MediaMessageFlow> flowMap;
    2: i64 cacheTtlMillis;
}

// ---- Chats (docs/src/prepare/line-api.md §4.3, §5.6) ----

// Fields: linejs thrift.ts `GetAllChatMidsRequest` L8925-L8936 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L8925-L8936).
struct GetAllChatMidsRequest {
    1: bool withMemberChats;
    2: bool withInvitedChats;
}

// Fields: linejs thrift.ts `GetAllChatMidsResponse` L8937-L8948 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L8937-L8948).
struct GetAllChatMidsResponse {
    1: set<string> memberChatMids;
    2: set<string> invitedChatMids;
}

// Fields: linejs thrift.ts `GetChatsRequest` L9222-L9238 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L9222-L9238).
struct GetChatsRequest {
    1: list<string> chatMids;
    2: bool withMembers;
    3: bool withInvitees;
}

// Fields: linejs thrift.ts `GetChatsResponse` L9239-L9245 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L9239-L9245).
struct GetChatsResponse {
    1: list<Chat> chats;
}

// Fields: linejs thrift.ts `Chat` L6034-L6075 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L6034-L6075).
struct Chat {
    1: ChatType type;
    2: string chatMid;
    3: i64 createdTime;
    4: bool notificationDisabled;
    5: i64 favoriteTimestamp;
    6: string chatName;
    7: string picturePath;
    8: Extra extra;
}

// Fields: linejs thrift.ts `Pb1_C13208v4` L16955-L16966 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16955-L16966).
// Name: chrline.thrift `Extra` L7362-L7365 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7362-L7365).
struct Extra {
    1: GroupExtra groupExtra;
    2: PeerExtra peerExtra;
}

// Fields: linejs thrift.ts `GroupExtra` L12352-L12400 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L12352-L12400).
struct GroupExtra {
    1: string creator;
    2: bool preventedJoinByTicket;
    3: string invitationTicket;
    4: map<string, i64> memberMids;
    5: map<string, i64> inviteeMids;
    6: bool addFriendDisabled;
    7: bool ticketDisabled;
    8: bool autoName;
    9: bool penalized;
}

// Fields: linejs thrift.ts `Pb1_A6` L16756-L16756 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16756-L16756).
// Name: chrline.thrift `PeerExtra` L7377-L7379 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7377-L7379).
struct PeerExtra {
}

// ---- Contacts and profile (docs/src/prepare/line-api.md §4.1, §4.2, §5.5) ----

// Fields: linejs thrift.ts `Profile` L18035-L18147 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18035-L18147).
struct Profile {
    1: string mid;
    3: string userid;
    10: string phone;
    11: string email;
    12: string regionCode;
    20: string displayName;
    21: string phoneticName;
    22: string pictureStatus;
    23: string thumbnailUrl;
    24: string statusMessage;
    31: bool allowSearchByUserid;
    32: bool allowSearchByEmail;
    33: string picturePath;
    34: string musicProfile;
    35: string videoProfile;
    36: map<string, string> statusMessageContentMetadata;
    37: AvatarProfile avatarProfile;
    38: bool nftProfile;
    39: PictureSource pictureSource;
    40: string profileId;
    41: ProfileType profileType;
    42: i64 createdTimeMillis;
}

// Fields: linejs thrift.ts `AvatarProfile` L4293-L4314 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L4293-L4314).
struct AvatarProfile {
    1: string version;
    2: i64 updatedMillis;
    3: string thumbnail;
    4: bool usablePublicly;
}

// Fields: linejs thrift.ts `Contact` L6886-L7048 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L6886-L7048).
struct Contact {
    1: string mid;
    2: i64 createdTime;
    10: ContactType type;
    11: ContactStatus status;
    21: ContactRelation relation;
    22: string displayName;
    23: string phoneticName;
    24: string pictureStatus;
    25: string thumbnailUrl;
    26: string statusMessage;
    27: string displayNameOverridden;
    28: i64 favoriteTime;
    31: bool capableVoiceCall;
    32: bool capableVideoCall;
    33: bool capableMyhome;
    34: bool capableBuddy;
    35: i32 attributes;
    36: i64 settings;
    37: string picturePath;
    38: string recommendParams;
    39: FriendRequestStatus friendRequestStatus;
    40: string musicProfile;
    42: string videoProfile;
    43: map<string, string> statusMessageContentMetadata;
    44: AvatarProfile avatarProfile;
    45: string friendRingtone;
    46: string friendRingbackTone;
    47: bool nftProfile;
    48: PictureSource pictureSource;
    49: string profileId;
    50: bool premiumBlocked;
    51: bool hiddenFromList;
}

// Name and fields: chrline.thrift L7157-L7161 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7157-L7161); not in thrift.ts.
struct GetContactsV2Request {
    1: list<string> targetUserMids;
    2: set<ContactCalendarEventType> neededContactCalendarEvents;
    3: bool withUserStatus;
}

// Fields: linejs thrift.ts `GetContactsV2Response` L38950-L38957 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L38950-L38957).
struct GetContactsV2Response {
    1: map<string, ContactEntry> contacts;
}

// Fields: linejs thrift.ts `ContactEntry` L38958-L38979 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L38958-L38979).
struct ContactEntry {
    1: UserStatus userStatus;
    2: i64 snapshotTimeMillis;
    3: Contact contact;
    4: ContactCalendarEvents calendarEvents;
}

// Fields: linejs thrift.ts `ContactCalendarEvents` L7076-L7083 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7076-L7083).
// Field 1 `events` typed `map<ContactCalendarEventType, ContactCalendarEvent>` as in chrline.thrift (same wire type as thrift.ts `map<i32, ContactCalendarEvent>`).
struct ContactCalendarEvents {
    1: map<ContactCalendarEventType, ContactCalendarEvent> events;
}

// Fields: linejs thrift.ts `ContactCalendarEvent` L7049-L7075 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7049-L7075).
struct ContactCalendarEvent {
    1: string id;
    2: ContactCalendarEventState state;
    3: i32 year;
    4: i32 month;
    5: i32 day;
}

// ---- E2EE keys (docs/src/prepare/line-api.md §4.6) ----

// Fields: linejs thrift.ts `Pb1_C13097n4` L16826-L16848 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16826-L16848).
// Name: chrline.thrift `E2EEPublicKey` L7191-L7196 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7191-L7196).
struct E2EEPublicKey {
    1: i32 version;
    2: i32 keyId;
    4: binary keyData;
    5: i64 createdTime;
}

// Fields: linejs thrift.ts `E2EENegotiationResult` L7908-L7924 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7908-L7924).
// Field 1 `allowedTypes` typed `set<ContentType>` as in chrline.thrift (same wire type as thrift.ts `set<i32>`).
struct E2EENegotiationResult {
    1: set<ContentType> allowedTypes;
    2: E2EEPublicKey publicKey;
    3: i32 specVersion;
}

// Fields: linejs thrift.ts `Pb1_U3` L17029-L17075 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L17029-L17075).
// Name: chrline.thrift `E2EEGroupSharedKey` L7299-L7309 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7299-L7309).
// Field 7 `encryptedSharedKey` `binary`: binary as in chrline.thrift.
// Field 8 `allowedTypes` typed `set<ContentType>` as in chrline.thrift (same wire type as thrift.ts `set<i32>`).
struct E2EEGroupSharedKey {
    1: i32 keyVersion;
    2: i32 groupKeyId;
    3: string creator;
    4: i32 creatorKeyId;
    5: string receiver;
    6: i32 receiverKeyId;
    7: binary encryptedSharedKey;
    8: set<ContentType> allowedTypes;
    9: i32 specVersion;
}

// Fields: linejs thrift.ts `Pb1_V3` L17076-L17102 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L17076-L17102).
// Field 4 `publicKey` `binary`: binary: raw key bytes.
// Field 5 `privateKey` `binary`: binary: raw key bytes.
struct E2EEKey {
    1: i32 version;
    2: i32 keyId;
    4: binary publicKey;
    5: binary privateKey;
    6: i64 createdTime;
}

// Fields: linejs thrift.ts `E2EEKeyChain` L7875-L7881 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7875-L7881).
struct E2EEKeyChain {
    1: list<E2EEKey> keychain;
}

// ---- Owned sticker and emoji products (ShopService, docs/src/prepare/line-api.md §4.11) ----

// Fields: linejs thrift.ts `Locale` L14764-L14775 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L14764-L14775).
struct Locale {
    1: string language;
    2: string country;
}

// Fields: linejs thrift.ts `ProductSummaryList` L17975-L17991 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L17975-L17991).
struct ProductSummaryList {
    1: list<ProductSummary> productList;
    2: i32 offset;
    3: i32 totalSize;
}

// Fields: linejs thrift.ts `ProductSummary` L17855-L17927 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L17855-L17927).
// Omitted (skipped when decoding): 25 `applicationVersionRange`, 100 `promotionInfo`.
struct ProductSummary {
    1: string id;
    11: string name;
    21: i64 latestVersion;
    32: bool grantedByDefault;
    92: map<string, string> attributes;
    93: ProductTypeSummary productTypeSummary;
    94: i64 validUntil;
    95: i32 validFor;
    96: i64 installedTime;
    97: ProductAvailability availability;
    98: string authorId;
    99: bool canAutoDownload;
}

// Fields: linejs thrift.ts `Ob1_P0` L16236-L16252 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16236-L16252).
// Name: CHRLINE-Thrift subs/ShopService/ttypes.thrift `ProductTypeSummary` L436-L440
// (https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/ShopService/ttypes.thrift#L436-L440).
// Omitted: 2 `themeSummary` (themes are not offered).
struct ProductTypeSummary {
    1: StickerSummary stickerSummary;
    3: SticonSummary sticonSummary;
}

// Fields: linejs thrift.ts `StickerSummary` L24023-L24074 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L24023-L24074).
// Omitted: 6 `nameTextProperty`, 8 `popupLayer`, 9 `stickerSize`.
struct StickerSummary {
    1: list<StickerIdRange> stickerIdRanges;
    2: i64 suggestVersion;
    3: string stickerHash;
    4: bool defaultDisplayOnKeyboard;
    5: StickerResourceType stickerResourceType;
    7: bool availableForPhotoEdit;
    10: bool availableForCombinationSticker;
}

// Fields: linejs thrift.ts `StickerIdRange` L23862-L23873 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L23862-L23873).
struct StickerIdRange {
    1: i64 start;
    2: i32 size;
}

// Fields: linejs thrift.ts `SticonSummary` L24097-L24113 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L24097-L24113).
struct SticonSummary {
    1: i64 suggestVersion;
    2: bool availableForPhotoEdit;
    3: SticonResourceType sticonResourceType;
}

// ---- Enums ----

// Values: linejs thrift.ts `ErrorCode` L268-L399 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L268-L399).
enum ErrorCode {
    ILLEGAL_ARGUMENT = 0;
    AUTHENTICATION_FAILED = 1;
    DB_FAILED = 2;
    INVALID_STATE = 3;
    EXCESSIVE_ACCESS = 4;
    NOT_FOUND = 5;
    INVALID_LENGTH = 6;
    NOT_AVAILABLE_USER = 7;
    NOT_AUTHORIZED_DEVICE = 8;
    INVALID_MID = 9;
    NOT_A_MEMBER = 10;
    INCOMPATIBLE_APP_VERSION = 11;
    NOT_READY = 12;
    NOT_AVAILABLE_SESSION = 13;
    NOT_AUTHORIZED_SESSION = 14;
    SYSTEM_ERROR = 15;
    NO_AVAILABLE_VERIFICATION_METHOD = 16;
    NOT_AUTHENTICATED = 17;
    INVALID_IDENTITY_CREDENTIAL = 18;
    NOT_AVAILABLE_IDENTITY_IDENTIFIER = 19;
    INTERNAL_ERROR = 20;
    NO_SUCH_IDENTITY_IDENFIER = 21;
    DEACTIVATED_ACCOUNT_BOUND_TO_THIS_IDENTITY = 22;
    ILLEGAL_IDENTITY_CREDENTIAL = 23;
    UNKNOWN_CHANNEL = 24;
    NO_SUCH_MESSAGE_BOX = 25;
    NOT_AVAILABLE_MESSAGE_BOX = 26;
    CHANNEL_DOES_NOT_MATCH = 27;
    NOT_YOUR_MESSAGE = 28;
    MESSAGE_DEFINED_ERROR = 29;
    USER_CANNOT_ACCEPT_PRESENTS = 30;
    USER_NOT_STICKER_OWNER = 32;
    MAINTENANCE_ERROR = 33;
    ACCOUNT_NOT_MATCHED = 34;
    ABUSE_BLOCK = 35;
    NOT_FRIEND = 36;
    NOT_ALLOWED_CALL = 37;
    BLOCK_FRIEND = 38;
    INCOMPATIBLE_VOIP_VERSION = 39;
    INVALID_SNS_ACCESS_TOKEN = 40;
    EXTERNAL_SERVICE_NOT_AVAILABLE = 41;
    NOT_ALLOWED_ADD_CONTACT = 42;
    NOT_CERTIFICATED = 43;
    NOT_ALLOWED_SECONDARY_DEVICE = 44;
    INVALID_PIN_CODE = 45;
    EXCEED_FILE_MAX_SIZE = 47;
    EXCEED_DAILY_QUOTA = 48;
    NOT_SUPPORT_SEND_FILE = 49;
    MUST_UPGRADE = 50;
    NOT_AVAILABLE_PIN_CODE_SESSION = 51;
    EXPIRED_REVISION = 52;
    NOT_YET_PHONE_NUMBER = 54;
    BAD_CALL_NUMBER = 55;
    UNAVAILABLE_CALL_NUMBER = 56;
    NOT_SUPPORT_CALL_SERVICE = 57;
    CONGESTION_CONTROL = 58;
    NO_BALANCE = 59;
    NOT_PERMITTED_CALLER_ID = 60;
    NO_CALLER_ID_LIMIT_EXCEEDED = 61;
    CALLER_ID_VERIFICATION_REQUIRED = 62;
    NO_CALLER_ID_LIMIT_EXCEEDED_AND_VERIFICATION_REQUIRED = 63;
    MESSAGE_NOT_FOUND = 64;
    INVALID_ACCOUNT_MIGRATION_PINCODE_FORMAT = 65;
    ACCOUNT_MIGRATION_PINCODE_NOT_MATCHED = 66;
    ACCOUNT_MIGRATION_PINCODE_BLOCKED = 67;
    INVALID_PASSWORD_FORMAT = 69;
    FEATURE_RESTRICTED = 70;
    MESSAGE_NOT_DESTRUCTIBLE = 71;
    PAID_CALL_REDEEM_FAILED = 72;
    PREVENTED_JOIN_BY_TICKET = 73;
    SEND_MESSAGE_NOT_PERMITTED_FROM_LINE_AT = 75;
    SEND_MESSAGE_NOT_PERMITTED_WHILE_AUTO_REPLY = 76;
    SECURITY_CENTER_NOT_VERIFIED = 77;
    SECURITY_CENTER_BLOCKED_BY_SETTING = 78;
    SECURITY_CENTER_BLOCKED = 79;
    TALK_PROXY_EXCEPTION = 80;
    E2EE_INVALID_PROTOCOL = 81;
    E2EE_RETRY_ENCRYPT = 82;
    E2EE_UPDATE_SENDER_KEY = 83;
    E2EE_UPDATE_RECEIVER_KEY = 84;
    E2EE_INVALID_ARGUMENT = 85;
    E2EE_INVALID_VERSION = 86;
    E2EE_SENDER_DISABLED = 87;
    E2EE_RECEIVER_DISABLED = 88;
    E2EE_SENDER_NOT_ALLOWED = 89;
    E2EE_RECEIVER_NOT_ALLOWED = 90;
    E2EE_RESEND_FAIL = 91;
    E2EE_RESEND_OK = 92;
    HITOKOTO_BACKUP_NO_AVAILABLE_DATA = 93;
    E2EE_UPDATE_PRIMARY_DEVICE = 94;
    SUCCESS = 95;
    CANCEL = 96;
    E2EE_PRIMARY_NOT_SUPPORT = 97;
    E2EE_RETRY_PLAIN = 98;
    E2EE_RECREATE_GROUP_KEY = 99;
    E2EE_GROUP_TOO_MANY_MEMBERS = 100;
    SERVER_BUSY = 101;
    NOT_ALLOWED_ADD_FOLLOW = 102;
    INCOMING_FRIEND_REQUEST_LIMIT = 103;
    OUTGOING_FRIEND_REQUEST_LIMIT = 104;
    OUTGOING_FRIEND_REQUEST_QUOTA = 105;
    DUPLICATED = 106;
    BANNED = 107;
    NOT_AN_INVITEE = 108;
    NOT_AN_OUTSIDER = 109;
    EMPTY_GROUP = 111;
    EXCEED_FOLLOW_LIMIT = 112;
    UNSUPPORTED_ACCOUNT_TYPE = 113;
    AGREEMENT_REQUIRED = 114;
    SHOULD_RETRY = 115;
    OVER_MAX_CHATS_PER_USER = 116;
    NOT_AVAILABLE_API = 117;
    INVALID_OTP = 118;
    MUST_REFRESH_V3_TOKEN = 119;
    ALREADY_EXPIRED = 120;
    USER_NOT_STICON_OWNER = 121;
    REFRESH_MEDIA_FLOW = 122;
    EXCEED_FOLLOWER_LIMIT = 123;
    INCOMPATIBLE_APP_TYPE = 124;
    NOT_PREMIUM = 125;
    BITMAX_ACCOUNT_EXIST = 126;
    MESSAGE_NOT_EDITABLE = 127;
    MESSAGE_NOT_EDITABLE_TIMELIMIT = 128;
    SCHEDULED_MESSAGE_TIMELIMIT = 129;
    SCHEDULED_MESSAGE_SERVER_TIMESLOT_LIMIT = 130;
    SCHEDULED_MESSAGE_USER_TOTAL_LIMIT = 131;
    SCHEDULED_MESSAGE_USER_TIMESLOT_LIMIT = 132;
    SCHEDULED_MESSAGE_UPDATE_TIMELIMIT = 133;
    SCHEDULED_MESSAGE_RESCHEDULE_TIMELIMIT = 134;
    NOT_LAB_ENABLED = 135;
}

// Values: linejs thrift.ts `q80_EnumC33651c` L2516-L2525 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L2516-L2525).
// Name: chrline.thrift `SecondaryQrCodeErrorCode` L5973-L5982 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L5973-L5982).
enum SecondaryQrCodeErrorCode {
    INTERNAL_ERROR = 0;
    ILLEGAL_ARGUMENT = 1;
    VERIFICATION_FAILED = 2;
    NOT_ALLOWED_QR_CODE_LOGIN = 3;
    VERIFICATION_NOTICE_FAILED = 4;
    RETRY_LATER = 5;
    INVALID_CONTEXT = 100;
    APP_UPGRADE_REQUIRED = 101;
}

// Values: linejs thrift.ts `P70_g` L943-L946 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L943-L946).
// Name: chrline.thrift `AccessTokenRefreshErrorCode` L5912-L5915 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L5912-L5915).
enum AccessTokenRefreshErrorCode {
    INVALID_REQUEST = 1000;
    RETRY_REQUIRED = 1001;
}

// Values: linejs thrift.ts `Pb1_V7` L1389-L1400 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1389-L1400).
// Name: chrline.thrift `TalkSyncReason` L6149-L6159 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6149-L6159).
enum TalkSyncReason {
    UNSPECIFIED = 0;
    UNKNOWN = 1;
    INITIALIZATION = 2;
    OPERATION = 3;
    FULL_SYNC = 4;
    AUTO_REPAIR = 5;
    MANUAL_REPAIR = 6;
    INTERNAL = 7;
    USER_INITIATED = 8;
    PREMIUM_BACKUP_RESTORE = 9;
}

// Values: linejs thrift.ts `Pb1_J4` L1282-L1288 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1282-L1288).
// Name: ours (no readable upstream name).
enum FullSyncRequestReason {
    OTHER = 0;
    INITIALIZATION = 1;
    PERIODIC_SYNC = 2;
    MANUAL_SYNC = 3;
    LOCAL_DB_CORRUPTED = 4;
}

// Values and name: chrline.thrift `SyncTriggerReason` L6603-L6610 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6603-L6610); not in thrift.ts.
enum SyncTriggerReason {
    UNKNOWN = 0;
    REVISION_GAP_TOO_LARGE_CLIENT = 1;
    REVISION_GAP_TOO_LARGE_SERVER = 2;
    OPERATION_EXPIRED = 3;
    REVISION_HOLE = 4;
    FORCE_TRIGGERED = 5;
}

// Values and name: chrline.thrift `SyncCategories` L6680-L6689 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6680-L6689); not in thrift.ts.
enum SyncCategories {
    ALL = 0;
    PROFILE = 1;
    SETTINGS = 2;
    CONFIGURATIONS = 3;
    CONTACT = 4;
    GROUP = 5;
    E2EE = 6;
    MESSAGE = 7;
}

// Values: linejs thrift.ts `Pb1_EnumC13209v5` L1125-L1186 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1125-L1186).
// Name: chrline.thrift `GlobalEventType` L6635-L6678 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6635-L6678).
enum GlobalEventType {
    DUMMY = 0;
    NOTICE = 1;
    MORETAB = 2;
    STICKERSHOP = 3;
    CHANNEL = 4;
    DENY_KEYWORD = 5;
    CONNECTIONINFO = 6;
    BUDDY = 7;
    TIMELINEINFO = 8;
    THEMESHOP = 9;
    CALLRATE = 10;
    CONFIGURATION = 11;
    STICONSHOP = 12;
    SUGGESTDICTIONARY = 13;
    SUGGESTSETTINGS = 14;
    USERSETTINGS = 15;
    ANALYTICSINFO = 16;
    SEARCHPOPULARKEYWORD = 17;
    SEARCHNOTICE = 18;
    TIMELINE = 19;
    SEARCHPOPULARCATEGORY = 20;
    EXTENDEDPROFILE = 21;
    SEASONALMARKETING = 22;
    NEWSTAB = 23;
    SUGGESTDICTIONARYV2 = 24;
    CHATAPPSYNC = 25;
    AGREEMENTS = 26;
    INSTANTNEWS = 27;
    EMOJI_MAPPING = 28;
    SEARCHBARKEYWORDS = 29;
    SHOPPING = 30;
    CHAT_EFFECT_BACKGROUND = 31;
    CHAT_EFFECT_KEYWORD = 32;
    SEARCHINDEX = 33;
    HUBTAB = 34;
    PAY_RULE_UPDATED = 35;
    SMARTCH = 36;
    HOME_SERVICE_LIST = 37;
    TIMELINESTORY = 38;
    WALLET_TAB = 39;
    POD_TAB = 40;
    HOME_SAFETY_CHECK = 41;
    HOME_SEASONAL_EFFECT = 42;
    OPENCHAT_MAIN = 43;
    CHAT_EFFECT_CONTENT_METADATA_TAG = 44;
    VOOM_LIVE_STATE_CHANGED = 45;
    PROFILE_STUDIO_N_BADGE = 46;
    LYP_FONT = 47;
    TIMELINESTORY_OA = 48;
    TRAVEL = 49;
    PORTALTAB_GNB_DOT = 50;
    NEWS_ROW_TAB = 51;
    GCS_REFRESH = 52;
    GCS_REFRESH_ALL = 53;
    ASSET_META_POPUP = 54;
    AI_FRIENDS = 55;
    COMMERCE_TW_TAB = 56;
    PREMIUM_PRODUCT_DEFINITION = 57;
    DATAMODE = 58;
    GCS_CONSUMABLE_BADGE = 59;
}

// Values: linejs thrift.ts `NotificationStatus` L534-L562 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L534-L562).
enum NotificationStatus {
    NOTIFICATION_ITEM_EXIST = 1;
    TIMELINE_ITEM_EXIST = 2;
    NOTE_GROUP_NEW_ITEM_EXIST = 4;
    TIMELINE_BUDDYGROUP_CHANGED = 8;
    NOTE_ONE_TO_ONE_NEW_ITEM_EXIST = 16;
    ALBUM_ITEM_EXIST = 32;
    TIMELINE_ITEM_DELETED = 64;
    OTOGROUP_ITEM_EXIST = 128;
    GROUPHOME_NEW_ITEM_EXIST = 256;
    GROUPHOME_HIDDEN_ITEM_CHANGED = 512;
    NOTIFICATION_ITEM_CHANGED = 1024;
    BEAD_ITEM_HIDE = 2048;
    BEAD_ITEM_SHOW = 4096;
    LINE_TICKET_UPDATED = 8192;
    TIMELINE_STORY_UPDATED = 16384;
    SMARTCH_UPDATED = 32768;
    AVATAR_UPDATED = 65536;
    HOME_NOTIFICATION_ITEM_EXIST = 131072;
    TIMELINE_REBOOT_COMPLETED = 262144;
    TIMELINE_GUIDE_STORY_UPDATED = 524288;
    TIMELINE_F2F_COMPLETED = 1048576;
    VOOM_LIVE_STATE_CHANGED = 2097152;
    VOOM_ACTIVITY_REWARD_ITEM_EXIST = 4194304;
    LINE_TODAY_PROFILE_UPDATED = 8388608;
    AI_FRIENDS_EVENT_EXIST = 16777216;
    CALENDAR_ITEM_EXIST = 33554432;
    WALLET_NOTIFICATION_ITEM_EXIST = 67108864;
}

// Values: linejs thrift.ts `OpType` L786-L942 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L786-L942).
enum OpType {
    END_OF_OPERATION = 0;
    UPDATE_PROFILE = 1;
    NOTIFIED_UPDATE_PROFILE = 2;
    REGISTER_USERID = 3;
    ADD_CONTACT = 4;
    NOTIFIED_ADD_CONTACT = 5;
    BLOCK_CONTACT = 6;
    UNBLOCK_CONTACT = 7;
    NOTIFIED_RECOMMEND_CONTACT = 8;
    CREATE_GROUP = 9;
    UPDATE_GROUP = 10;
    NOTIFIED_UPDATE_GROUP = 11;
    INVITE_INTO_GROUP = 12;
    NOTIFIED_INVITE_INTO_GROUP = 13;
    LEAVE_GROUP = 14;
    NOTIFIED_LEAVE_GROUP = 15;
    ACCEPT_GROUP_INVITATION = 16;
    NOTIFIED_ACCEPT_GROUP_INVITATION = 17;
    KICKOUT_FROM_GROUP = 18;
    NOTIFIED_KICKOUT_FROM_GROUP = 19;
    CREATE_ROOM = 20;
    INVITE_INTO_ROOM = 21;
    NOTIFIED_INVITE_INTO_ROOM = 22;
    LEAVE_ROOM = 23;
    NOTIFIED_LEAVE_ROOM = 24;
    SEND_MESSAGE = 25;
    RECEIVE_MESSAGE = 26;
    SEND_MESSAGE_RECEIPT = 27;
    RECEIVE_MESSAGE_RECEIPT = 28;
    SEND_CONTENT_RECEIPT = 29;
    RECEIVE_ANNOUNCEMENT = 30;
    CANCEL_INVITATION_GROUP = 31;
    NOTIFIED_CANCEL_INVITATION_GROUP = 32;
    NOTIFIED_UNREGISTER_USER = 33;
    REJECT_GROUP_INVITATION = 34;
    NOTIFIED_REJECT_GROUP_INVITATION = 35;
    UPDATE_SETTINGS = 36;
    NOTIFIED_REGISTER_USER = 37;
    INVITE_VIA_EMAIL = 38;
    NOTIFIED_REQUEST_RECOVERY = 39;
    SEND_CHAT_CHECKED = 40;
    SEND_CHAT_REMOVED = 41;
    NOTIFIED_FORCE_SYNC = 42;
    SEND_CONTENT = 43;
    SEND_MESSAGE_MYHOME = 44;
    NOTIFIED_UPDATE_CONTENT_PREVIEW = 45;
    REMOVE_ALL_MESSAGES = 46;
    NOTIFIED_UPDATE_PURCHASES = 47;
    DUMMY = 48;
    UPDATE_CONTACT = 49;
    NOTIFIED_RECEIVED_CALL = 50;
    CANCEL_CALL = 51;
    NOTIFIED_REDIRECT = 52;
    NOTIFIED_CHANNEL_SYNC = 53;
    FAILED_SEND_MESSAGE = 54;
    NOTIFIED_READ_MESSAGE = 55;
    FAILED_EMAIL_CONFIRMATION = 56;
    NOTIFIED_CHAT_CONTENT = 58;
    NOTIFIED_PUSH_NOTICENTER_ITEM = 59;
    NOTIFIED_JOIN_CHAT = 60;
    NOTIFIED_LEAVE_CHAT = 61;
    NOTIFIED_TYPING = 62;
    FRIEND_REQUEST_ACCEPTED = 63;
    DESTROY_MESSAGE = 64;
    NOTIFIED_DESTROY_MESSAGE = 65;
    UPDATE_PUBLICKEYCHAIN = 66;
    NOTIFIED_UPDATE_PUBLICKEYCHAIN = 67;
    NOTIFIED_BLOCK_CONTACT = 68;
    NOTIFIED_UNBLOCK_CONTACT = 69;
    UPDATE_GROUPPREFERENCE = 70;
    NOTIFIED_PAYMENT_EVENT = 71;
    REGISTER_E2EE_PUBLICKEY = 72;
    NOTIFIED_E2EE_KEY_EXCHANGE_REQ = 73;
    NOTIFIED_E2EE_KEY_EXCHANGE_RESP = 74;
    NOTIFIED_E2EE_MESSAGE_RESEND_REQ = 75;
    NOTIFIED_E2EE_MESSAGE_RESEND_RESP = 76;
    NOTIFIED_E2EE_KEY_UPDATE = 77;
    NOTIFIED_BUDDY_UPDATE_PROFILE = 78;
    NOTIFIED_UPDATE_LINEAT_TABS = 79;
    UPDATE_ROOM = 80;
    NOTIFIED_BEACON_DETECTED = 81;
    UPDATE_EXTENDED_PROFILE = 82;
    ADD_FOLLOW = 83;
    NOTIFIED_ADD_FOLLOW = 84;
    DELETE_FOLLOW = 85;
    NOTIFIED_DELETE_FOLLOW = 86;
    UPDATE_TIMELINE_SETTINGS = 87;
    NOTIFIED_FRIEND_REQUEST = 88;
    UPDATE_RINGBACK_TONE = 89;
    NOTIFIED_POSTBACK = 90;
    RECEIVE_READ_WATERMARK = 91;
    NOTIFIED_MESSAGE_DELIVERED = 92;
    NOTIFIED_UPDATE_CHAT_BAR = 93;
    NOTIFIED_CHATAPP_INSTALLED = 94;
    NOTIFIED_CHATAPP_UPDATED = 95;
    NOTIFIED_CHATAPP_NEW_MARK = 96;
    NOTIFIED_CHATAPP_DELETED = 97;
    NOTIFIED_CHATAPP_SYNC = 98;
    NOTIFIED_UPDATE_MESSAGE = 99;
    UPDATE_CHATROOMBGM = 100;
    NOTIFIED_UPDATE_CHATROOMBGM = 101;
    UPDATE_RINGTONE = 102;
    UPDATE_USER_SETTINGS = 118;
    NOTIFIED_UPDATE_STATUS_BAR = 119;
    CREATE_CHAT = 120;
    UPDATE_CHAT = 121;
    NOTIFIED_UPDATE_CHAT = 122;
    INVITE_INTO_CHAT = 123;
    NOTIFIED_INVITE_INTO_CHAT = 124;
    CANCEL_CHAT_INVITATION = 125;
    NOTIFIED_CANCEL_CHAT_INVITATION = 126;
    DELETE_SELF_FROM_CHAT = 127;
    NOTIFIED_DELETE_SELF_FROM_CHAT = 128;
    ACCEPT_CHAT_INVITATION = 129;
    NOTIFIED_ACCEPT_CHAT_INVITATION = 130;
    REJECT_CHAT_INVITATION = 131;
    DELETE_OTHER_FROM_CHAT = 132;
    NOTIFIED_DELETE_OTHER_FROM_CHAT = 133;
    NOTIFIED_CONTACT_CALENDAR_EVENT = 134;
    NOTIFIED_CONTACT_CALENDAR_EVENT_ALL = 135;
    UPDATE_THINGS_OPERATIONS = 136;
    SEND_CHAT_HIDDEN = 137;
    CHAT_META_SYNC_ALL = 138;
    SEND_REACTION = 139;
    NOTIFIED_SEND_REACTION = 140;
    NOTIFIED_UPDATE_PROFILE_CONTENT = 141;
    FAILED_DELIVERY_MESSAGE = 142;
    SEND_ENCRYPTED_E2EE_KEY_REQUESTED = 143;
    CHANNEL_PAAK_AUTHENTICATION_REQUESTED = 144;
    UPDATE_PIN_STATE = 145;
    NOTIFIED_PREMIUMBACKUP_STATE_CHANGED = 146;
    CREATE_MULTI_PROFILE = 147;
    MULTI_PROFILE_STATUS_CHANGED = 148;
    DELETE_MULTI_PROFILE = 149;
    UPDATE_PROFILE_MAPPING = 150;
    DELETE_PROFILE_MAPPING = 151;
    NOTIFIED_DESTROY_NOTICENTER_PUSH = 152;
    FORCE_KEY_BACKUP_HEADER_VALIDATION = 153;
    NOTIFIED_GCS_REACTION = 154;
    UPDATE_MESSAGE_REQUEST_BOX = 155;
    NOTIFIED_UPDATE_MESSAGE_REQUEST_BOX = 156;
    NOTIFIED_GCS_REFRESH_CONTENT = 157;
    EDIT_MESSAGE = 158;
    NOTIFIED_EDIT_MESSAGE = 159;
    UPDATE_SERVICE_CHAT = 160;
    MARK_SERVICE_CHAT_AS_READ = 161;
    UPDATE_SERVICE_CHAT_NOTIFICATION_TEXT = 162;
    ADD_SCHEDULED_MESSAGE = 163;
    UPDATE_SCHEDULED_MESSAGE = 164;
    DELETE_SCHEDULED_MESSAGE = 165;
    E2EE_REENCRYPT_SCHEDULED_MESSAGE = 166;
    SEND_FAILED_SCHEDULED_MESSAGE = 167;
    SEND_SUCCEEDED_SCHEDULED_MESSAGE = 168;
    LINE_AUTH_NOTIFICATION = 169;
    NOTIFIED_GCS_CONSUMABLE_BADGE = 170;
}

// Values: linejs thrift.ts `Pb1_EnumC13127p6` L1085-L1089 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1085-L1089).
// Name: chrline.thrift `OpStatus` L6291-L6295 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6291-L6295).
enum OpStatus {
    NORMAL = 0;
    ALERT_DISABLED = 1;
    ALWAYS = 2;
}

// Values: linejs thrift.ts `MIDType` L437-L446 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L437-L446).
enum MIDType {
    USER = 0;
    ROOM = 1;
    GROUP = 2;
    SQUARE = 3;
    SQUARE_CHAT = 4;
    SQUARE_MEMBER = 5;
    BOT = 6;
    SQUARE_THREAD = 7;
}

// Values: linejs thrift.ts `ContentType` L232-L256 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L232-L256).
enum ContentType {
    NONE = 0;
    IMAGE = 1;
    VIDEO = 2;
    AUDIO = 3;
    HTML = 4;
    PDF = 5;
    CALL = 6;
    STICKER = 7;
    PRESENCE = 8;
    GIFT = 9;
    GROUPBOARD = 10;
    APPLINK = 11;
    LINK = 12;
    CONTACT = 13;
    FILE = 14;
    LOCATION = 15;
    POSTNOTIFICATION = 16;
    RICH = 17;
    CHATEVENT = 18;
    MUSIC = 19;
    PAYMENT = 20;
    EXTIMAGE = 21;
    FLEX = 22;
}

// Values: linejs thrift.ts `Pb1_E7` L1000-L1004 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1000-L1004).
// Name: chrline.thrift `ServiceCode` L6314-L6318 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6314-L6318).
enum ServiceCode {
    UNKNOWN = 0;
    TALK = 1;
    SQUARE = 2;
}

// Values: linejs thrift.ts `Pb1_EnumC13015h6` L1048-L1053 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1048-L1053).
// Name: chrline.thrift `MessageRelationType` L6307-L6312 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6307-L6312).
enum MessageRelationType {
    FORWARD = 0;
    AUTO_REPLY = 1;
    SUBORDINATE = 2;
    REPLY = 3;
}

// Values: linejs thrift.ts `Pb1_B` L978-L982 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L978-L982).
// Name: chrline.thrift `AppExtensionType` L6320-L6324 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6320-L6324).
enum AppExtensionType {
    SIRI = 1;
    GOOGLE_ASSISTANT = 2;
    OS_SHARE = 3;
}

// Values: linejs thrift.ts `MessageReactionType` L2094-L2103 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L2094-L2103).
enum MessageReactionType {
    ALL = 0;
    UNDO = 1;
    NICE = 2;
    LOVE = 3;
    FUN = 4;
    AMAZING = 5;
    SAD = 6;
    OMG = 7;
}

// Values: linejs thrift.ts `Pb1_D6` L993-L999 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L993-L999).
// Name: chrline.thrift `PlaceSearchProvider` L6335-L6339 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6335-L6339).
enum PlaceSearchProvider {
    GOOGLE = 0;
    BAIDU = 1;
    FOURSQUARE = 2;
    YAHOOJAPAN = 3;
    KINGWAY = 4;
}

// Values: linejs thrift.ts `Pb1_EnumC13050k` L1070-L1076 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1070-L1076).
// Name: chrline.thrift `GeolocationAccuracyMode` L6341-L6347 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6341-L6347).
enum GeolocationAccuracyMode {
    UNKNOWN = 0;
    IOS_REDUCED_ACCURACY = 1;
    IOS_FULL_ACCURACY = 2;
    AOS_PRECISE_LOCATION = 3;
    AOS_APPROXIMATE_LOCATION = 4;
}

// Values and name: chrline.thrift `MediaMessageFlow` L6691-L6694 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6691-L6694); not in thrift.ts.
enum MediaMessageFlow {
    V1 = 1;
    V2 = 2;
}

// Values and name: chrline.thrift `FeatureType` L565-L568 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L565-L568); thrift.ts calls it `Pb1_EnumC13222w4`.
enum FeatureType {
    OBS_VIDEO = 1;
    OBS_GENERAL = 2;
}

// Values: linejs thrift.ts `Pb1_Z2` L1428-L1432 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1428-L1432).
// Name: chrline.thrift `CharType` (sic) L6523-L6527 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6523-L6527).
enum ChatType {
    GROUP = 0;
    ROOM = 1;
    PEER = 2;
}

// Values: linejs thrift.ts `ContactType` L212-L231 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L212-L231).
enum ContactType {
    MID = 0;
    PHONE = 1;
    EMAIL = 2;
    USERID = 3;
    PROXIMITY = 4;
    GROUP = 5;
    USER = 6;
    QRCODE = 7;
    PROMOTION_BOT = 8;
    CONTACT_MESSAGE = 9;
    FRIEND_REQUEST = 10;
    BEACON = 11;
    REPAIR = 128;
    FACEBOOK = 2305;
    SINA = 2306;
    RENREN = 2307;
    FEIXIN = 2308;
    BBM = 2309;
}

// Values: linejs thrift.ts `ContactStatus` L203-L211 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L203-L211).
enum ContactStatus {
    UNSPECIFIED = 0;
    FRIEND = 1;
    FRIEND_BLOCKED = 2;
    RECOMMEND = 3;
    RECOMMEND_BLOCKED = 4;
    DELETED = 5;
    DELETED_BLOCKED = 6;
}

// Values: linejs thrift.ts `Pb1_EnumC13151r3` L1109-L1113 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1109-L1113).
// Name: chrline.thrift `ContactRelation` L6406-L6410 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6406-L6410).
enum ContactRelation {
    ONEWAY = 0;
    BOTH = 1;
    NOT_REGISTERED = 2;
}

// Values: linejs thrift.ts `FriendRequestStatus` L412-L417 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L412-L417).
enum FriendRequestStatus {
    NONE = 0;
    AVAILABLE = 1;
    ALREADY_REQUESTED = 2;
    UNAVAILABLE = 3;
}

// Values and name: chrline.thrift `UserStatus` L6423-L6428 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6423-L6428); not in thrift.ts.
enum UserStatus {
    NORMAL = 0;
    UNBOUND = 1;
    UNREGISTERED = 2;
    UNKNOWN = 3;
}

// Values and name: chrline.thrift `ContactCalendarEventType` L6419-L6421 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6419-L6421); not in thrift.ts.
enum ContactCalendarEventType {
    BIRTHDAY = 0;
}

// Values: linejs thrift.ts `Pb1_EnumC13082m3` L1077-L1080 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1077-L1080).
// Name: chrline.thrift `ContactCalendarEventState` L6430-L6433 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6430-L6433).
enum ContactCalendarEventState {
    SHOW = 0;
    HIDE = 1;
}

// Values: linejs thrift.ts `Pb1_N6` L1326-L1332 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1326-L1332).
// Name: chrline.thrift `PictureSource` L6710-L6715 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L6710-L6715).
enum PictureSource {
    NFT = 1;
    AVATAR = 2;
    SNOW = 3;
    ARCZ = 4;
    FRENZ = 5;
}

// Values: linejs thrift.ts `Pb1_O6` L1343-L1346 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1343-L1346).
// Name: ours (no readable upstream name).
enum ProfileType {
    DEFAULT = 1;
    MULTI_PROFILE = 2;
}

// Values: linejs thrift.ts `Ob1_EnumC12652p1` L622-L646 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L622-L646).
// Name: CHRLINE-Thrift subs/Types.thrift `ShopErrorCode` L518-L542
// (https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/Types.thrift#L518-L542).
enum ShopErrorCode {
    UNKNOWN = 0;
    NONE = 1;
    ILLEGAL_ARGUMENT = 16641;
    NOT_FOUND = 16642;
    NOT_AVAILABLE = 16643;
    NOT_PAID_PRODUCT = 16644;
    NOT_FREE_PRODUCT = 16645;
    ALREADY_OWNED = 16646;
    ERROR_WITH_CUSTOM_MESSAGE = 16647;
    NOT_AVAILABLE_TO_RECIPIENT = 16648;
    NOT_AVAILABLE_FOR_CHANNEL_ID = 16649;
    NOT_SALE_FOR_COUNTRY = 16650;
    NOT_SALES_PERIOD = 16651;
    NOT_SALE_FOR_DEVICE = 16652;
    NOT_SALE_FOR_VERSION = 16653;
    ALREADY_EXPIRED = 16654;
    LIMIT_EXCEEDED = 16655;
    MISSING_CAPABILITY = 16656;
    AUTHENTICATION_FAILED = 16897;
    BALANCE_SHORTAGE = 17153;
    INTERNAL_SERVER_ERROR = 20737;
    SERVICE_IN_MAINTENANCE_MODE = 20738;
    SERVICE_UNAVAILABLE = 20739;
}

// Values: linejs thrift.ts `StickerResourceType` L1831-L1840 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1831-L1840).
enum StickerResourceType {
    STATIC = 1;
    ANIMATION = 2;
    SOUND = 3;
    ANIMATION_SOUND = 4;
    POPUP = 5;
    POPUP_SOUND = 6;
    NAME_TEXT = 7;
    PER_STICKER_TEXT = 8;
}

// Values: linejs thrift.ts `Ob1_F1` L687-L690 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L687-L690).
// Name: CHRLINE-Thrift subs/ShopService/ttypes.thrift `SticonResourceType` L25-L28
// (https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/ShopService/ttypes.thrift#L25-L28).
enum SticonResourceType {
    STATIC = 1;
    ANIMATION = 2;
}

// Values: linejs thrift.ts `Ob1_D0` L591-L595 (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L591-L595).
// Name: CHRLINE-Thrift subs/ShopService/ttypes.thrift `ProductAvailability` L326-L330
// (https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/ShopService/ttypes.thrift#L326-L330).
enum ProductAvailability {
    PURCHASE_ONLY = 0;
    PURCHASE_OR_SUBSCRIPTION = 1;
    SUBSCRIPTION_ONLY = 2;
}
