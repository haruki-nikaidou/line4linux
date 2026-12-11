// line4linux curated Thrift IDL subset: MVP service methods.
//
// Our own file (owner decision 2026-12-08, docs/src/prepare/line-api.md §7.3). Each method names
// the upstream source of its argument ids and result type. Short names used below:
// - `thrift.ts`: linejs packages/types/thrift.ts @ d97c818462528db0cee6bd93997fcf519cedbf6c
//   (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts),
//   Copyright (c) 2024-2026 Evex Developers, MIT License.
// - `chrline.thrift`: linejs resources/line/chrline.thrift @ d97c818462528db0cee6bd93997fcf519cedbf6c
//   (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift),
//   from CHRLINE, Copyright (c) 2021, DeachSword, BSD 3-Clause License.
// - `login/mod.ts`: linejs packages/linejs/base/login/mod.ts @ d97c818462528db0cee6bd93997fcf519cedbf6c
//   (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts).
// - `line.thrift (line-rs)`: line-rs resources/line.thrift @ 884203cb747193d83b476460a7a3a5e611f197bb
//   (https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift),
//   Copyright (c) 2026 Softnetics Company Limited and Evex Developers, MIT License.
// - `CHRLINE api.py`: CHRLINE/api.py @ 3ee320668e2da6fc04b50e2054b880e86d23434d
//   (https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py),
//   Copyright (c) 2021, DeachSword, BSD 3-Clause License.
// - `line.thrift`: linejs resources/line/line.thrift @ d97c818462528db0cee6bd93997fcf519cedbf6c
//   (https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift).
// - `CHRLINE ShopService.py`: CHRLINE/services/ShopService.py @ 3ee320668e2da6fc04b50e2054b880e86d23434d
//   (https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/ShopService.py).
// - CHRLINE-Thrift @ 49aed159e08d8db368add63fddc6c63562187068 (https://github.com/DeachSword/CHRLINE-Thrift):
//   DeachSword, Apache License 2.0.
// Full licence notices: `NOTICE`. Which methods are generated, and on which endpoint, is decided
// by `allowlist.txt`; the declared exception per endpoint is `Endpoint::exception` in Rust.

// TalkService (docs/src/prepare/line-api.md §4).
service TalkService {
    // Source: thrift.ts `noop_args` L35780-L35780; thrift.ts `noop_result` L35781-L35787; chrline.thrift L4676.
    void noop() throws (1: TalkException e);
    // Source: thrift.ts `getProfile_args` L33858-L33864; thrift.ts `getProfile_result` L33865-L33876; chrline.thrift L7653.
    Profile getProfile(1: TalkSyncReason syncReason) throws (1: TalkException e);
    // Source: thrift.ts `getAllContactIds_args` L30860-L30866; thrift.ts `getAllContactIds_result` L30867-L30878.
    list<string> getAllContactIds(1: TalkSyncReason syncReason) throws (1: TalkException e);
    // Source: chrline.thrift L7659; thrift.ts `getContact_result` L31939-L31950.
    Contact getContact(2: string id) throws (1: TalkException e);
    // Source: chrline.thrift L7660; thrift.ts `getContacts_result` L31985-L31996.
    list<Contact> getContacts(2: list<string> ids) throws (1: TalkException e);
    // Source: chrline.thrift L7661.
    GetContactsV2Response getContactsV2(1: GetContactsV2Request request, 2: TalkSyncReason syncReason) throws (1: TalkException e);
    // Source: thrift.ts `getAllChatMids_args` L30836-L30847; thrift.ts `getAllChatMids_result` L30848-L30859.
    GetAllChatMidsResponse getAllChatMids(1: GetAllChatMidsRequest request, 2: TalkSyncReason syncReason) throws (1: TalkException e);
    // Source: thrift.ts `getChats_args` L31751-L31762; thrift.ts `getChats_result` L31763-L31774.
    GetChatsResponse getChats(1: GetChatsRequest request, 2: TalkSyncReason syncReason) throws (1: TalkException e);
    // Source: thrift.ts `getMessageBoxes_args` L32941-L32952; thrift.ts `getMessageBoxes_result` L32953-L32964.
    MessageBoxList getMessageBoxes(2: MessageBoxListRequest messageBoxListRequest, 3: TalkSyncReason syncReason) throws (1: TalkException e);
    // Source: thrift.ts `getRecentMessagesV2_args` L33670-L33681; thrift.ts `getRecentMessagesV2_result` L33682-L33693.
    list<Message> getRecentMessagesV2(2: string messageBoxId, 3: i32 messagesCount) throws (1: TalkException e);
    // Source: thrift.ts `getPreviousMessagesV2WithRequest_args` L33646-L33657; thrift.ts `getPreviousMessagesV2WithRequest_result` L33658-L33669.
    list<Message> getPreviousMessagesV2WithRequest(2: GetPreviousMessagesV2Request request, 3: TalkSyncReason syncReason) throws (1: TalkException e);
    // Source: thrift.ts `sendMessage_args` L37508-L37519; thrift.ts `sendMessage_result` L37520-L37531.
    Message sendMessage(1: i32 seq, 2: Message message) throws (1: TalkException e);
    // Source: thrift.ts `sendChatChecked_args` L37426-L37447; thrift.ts `sendChatChecked_result` L37448-L37454.
    void sendChatChecked(1: i32 seq, 2: string chatMid, 3: string lastMessageId, 4: byte sessionId) throws (1: TalkException e);
    // Source: thrift.ts `unsendMessage_args` L38090-L38101; thrift.ts `unsendMessage_result` L38102-L38108.
    void unsendMessage(1: i32 seq, 2: string messageId) throws (1: TalkException e);
    // Source: thrift.ts `react_args` L36368-L36374; thrift.ts `react_result` L36375-L36381.
    void react(1: ReactRequest reactRequest) throws (1: TalkException e);
    // Source: thrift.ts `cancelReaction_args` L28934-L28940; thrift.ts `cancelReaction_result` L28941-L28947.
    void cancelReaction(1: CancelReactionRequest cancelReactionRequest) throws (1: TalkException e);
    // Source: thrift.ts `getMessageReadRange_args` L32965-L32976; thrift.ts `getMessageReadRange_result` L32977-L32988.
    list<TMessageReadRange> getMessageReadRange(2: list<string> chatIds, 3: TalkSyncReason syncReason) throws (1: TalkException e);
    // Source: thrift.ts `determineMediaMessageFlow_args` L30194-L30200; thrift.ts `determineMediaMessageFlow_result` L30201-L30212.
    DetermineMediaMessageFlowResponse determineMediaMessageFlow(1: DetermineMediaMessageFlowRequest request) throws (1: TalkException e);
    // Source: thrift.ts `getE2EEPublicKeys_result` L32224-L32235; chrline.thrift L4923.
    list<E2EEPublicKey> getE2EEPublicKeys() throws (1: TalkException e);
    // Source: chrline.thrift L7675; thrift.ts `registerE2EEPublicKey_result` L36525-L36536; thrift.ts args list a stray `1: uh e` (docs/src/prepare/line-api.md §7.1).
    E2EEPublicKey registerE2EEPublicKey(1: i32 reqSeq, 2: E2EEPublicKey publicKey) throws (1: TalkException e);
    // Source: thrift.ts `negotiateE2EEPublicKey_args` L35761-L35767; thrift.ts `negotiateE2EEPublicKey_result` L35768-L35779.
    E2EENegotiationResult negotiateE2EEPublicKey(2: string mid) throws (1: TalkException e);
    // Source: thrift.ts `getE2EEPublicKey_args` L32195-L32211; thrift.ts `getE2EEPublicKey_result` L32212-L32223.
    E2EEPublicKey getE2EEPublicKey(2: string mid, 3: i32 keyVersion, 4: i32 keyId) throws (1: TalkException e);
    // Source: thrift.ts `getLastE2EEPublicKeys_args` L32773-L32779; thrift.ts `getLastE2EEPublicKeys_result` L32780-L32792.
    map<string, E2EEPublicKey> getLastE2EEPublicKeys(2: string chatMid) throws (1: TalkException e);
    // Source: thrift.ts `registerE2EEGroupKey_args` L36449-L36476; thrift.ts `registerE2EEGroupKey_result` L36477-L36488.
    E2EEGroupSharedKey registerE2EEGroupKey(2: i32 keyVersion, 3: string chatMid, 4: list<string> members, 5: list<i32> keyIds, 6: list<binary> encryptedSharedKeys) throws (1: TalkException e);
    // Source: thrift.ts `getE2EEGroupSharedKey_args` L32128-L32144; thrift.ts `getE2EEGroupSharedKey_result` L32145-L32156.
    E2EEGroupSharedKey getE2EEGroupSharedKey(2: i32 keyVersion, 3: string chatMid, 4: i32 groupKeyId) throws (1: TalkException e);
    // Source: thrift.ts `getLastE2EEGroupSharedKey_args` L32749-L32760; thrift.ts `getLastE2EEGroupSharedKey_result` L32761-L32772.
    E2EEGroupSharedKey getLastE2EEGroupSharedKey(2: i32 keyVersion, 3: string chatMid) throws (1: TalkException e);
    // Source: thrift.ts `getLastOpRevision_result` L32793-L32804; chrline.thrift L7708.
    i64 getLastOpRevision() throws (1: TalkException e);
    // Source: thrift.ts `acquireEncryptedAccessToken_args` L26651-L26657; thrift.ts `acquireEncryptedAccessToken_result` L26658-L26669; chrline.thrift L7711.
    string acquireEncryptedAccessToken(2: FeatureType featureType) throws (1: TalkException e);
}

// SyncService (docs/src/prepare/line-api.md §4.7).
service SyncService {
    // Source: thrift.ts `sync_args` L37868-L37874; thrift.ts `sync_result` L37875-L37886; chrline.thrift L7761.
    SyncResponse sync(1: SyncRequest request) throws (1: TalkException e);
}

// SecondaryQrCodeLoginService (docs/src/prepare/line-api.md §3.2); exception: CHRLINE-Thrift SecondaryQrCodeLoginService.thrift L6-L9.
service SecondaryQrCodeLoginService {
    // Source: login/mod.ts L661-L663 (no arguments); CHRLINE api.py L405-L408.
    CreateQrSessionResponse createSession() throws (1: SecondaryQrCodeException e);
    // Source: login/mod.ts L833-L841; line.thrift (line-rs) L18246-L18260.
    CreateQrCodeForSecureResponse createQrCodeForSecure(1: CreateQrCodeRequest request) throws (1: SecondaryQrCodeException e);
    // Source: login/mod.ts L709-L726; line.thrift (line-rs) L20139-L20155.
    VerifyCertificateResponse verifyCertificate(1: VerifyCertificateRequest request) throws (1: SecondaryQrCodeException e);
    // Source: login/mod.ts L728-L736; line.thrift (line-rs) L18225-L18240.
    CreatePinCodeResponse createPinCode(1: CreatePinCodeRequest request) throws (1: SecondaryQrCodeException e);
    // Source: login/mod.ts L843-L881; line.thrift (line-rs) L19674-L19698.
    QrCodeLoginV2Response qrCodeLoginV2ForSecure(1: QrCodeLoginV2ForSecureRequest request) throws (1: SecondaryQrCodeException e);
}

// SecondaryQrCodeLoginPermitNoticeService, long-poll (docs/src/prepare/line-api.md §3.2).
service SecondaryQrCodeLoginPermitNoticeService {
    // Source: login/mod.ts L675-L707; line.thrift (line-rs) L18177-L18192.
    CheckQrCodeVerifiedResponse checkQrCodeVerified(1: CheckQrCodeVerifiedRequest request) throws (1: SecondaryQrCodeException e);
    // Source: login/mod.ts L738-L768; line.thrift (line-rs) L18160-L18175.
    CheckPinCodeVerifiedResponse checkPinCodeVerified(1: CheckPinCodeVerifiedRequest request) throws (1: SecondaryQrCodeException e);
}

// AccessTokenRefreshService (docs/src/prepare/line-api.md §3.6).
service AccessTokenRefreshService {
    // Source: thrift.ts `refresh_args` L36382-L36388; thrift.ts `refresh_result` L36389-L36400; chrline.thrift L7746.
    RefreshAccessTokenResponse refresh(1: RefreshAccessTokenRequest request) throws (1: AccessTokenRefreshException e);
    // Source: thrift.ts `reportRefreshedAccessToken_args` L36985-L36991; thrift.ts `reportRefreshedAccessToken_result` L36992-L37003.
    ReportRefreshedAccessTokenResponse reportRefreshedAccessToken(1: ReportRefreshedAccessTokenRequest request) throws (1: AccessTokenRefreshException e);
}

// AuthService (docs/src/prepare/line-api.md §3.7).
service AuthService {
    // Source: thrift.ts `logoutV2_result` L35624-L35630; line.thrift (line-rs) L17356-L17357.
    void logoutV2() throws (1: TalkException e);
    // Source: chrline.thrift L5389.
    void logoutZ() throws (1: TalkException e);
}

// ShopService (docs/src/prepare/line-api.md §4.11); exception: CHRLINE-Thrift ShopService.thrift L18.
service ShopService {
    // Source: linejs line.thrift `getOwnedProductSummaries_args` L14670-L14674 (args 2-5; linejs adds a stray
    // `1: LiffViewWithoutUserContextRequest` and an unresolved result, docs/src/prepare/line-api.md §4.11);
    // CHRLINE ShopService.py L62-L72; result: CHRLINE-Thrift subs/ShopService/ShopService.thrift L18
    // (https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/ShopService/ShopService.thrift#L18).
    ProductSummaryList getOwnedProductSummaries(2: string shopId, 3: i32 offset, 4: i32 limit, 5: Locale locale) throws (1: ShopException e);
}
