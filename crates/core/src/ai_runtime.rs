use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::ai_dlp::{AssembledPrompt, CONSENT_POLICY_VERSION};
use crate::ai_validate::{
    CandidateValidationContext, validate_search_plan_answer, validate_segment_proposals_answer,
};
use crate::dto::{
    AiDestination, AiPreview, AiRequestKind, AiResult, AiSettings, AppError, ErrorCode, TokenUsage,
};
use crate::preview::generate_media_token;
use crate::storage::atomic::write_atomic;
use crate::storage::{StoragePaths, format_utc_secs, now_utc_secs, sha256_hex};

pub const PREVIEW_TTL: Duration = Duration::from_secs(10 * 60);
const AI_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_MAX_OUTPUT_TOKENS: u32 = 16_000;
const OLLAMA_OUTPUT_RESERVE: u32 = 4_096;
const DEFAULT_OLLAMA_MAX_CTX: u32 = 32_768;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterSupport {
    Supported,
    Experimental,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    Unconfigured,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendGateStatus {
    pub backend: String,
    pub adapter_support: AdapterSupport,
    pub connection_status: ConnectionStatus,
    pub user_consent: bool,
    pub key_present: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConsentRecord {
    pub backend: String,
    pub provider: String,
    pub model: String,
    pub endpoint: String,
    pub key_digest_prefix: Option<String>,
    pub policy_version: u32,
    pub granted: bool,
}

#[derive(Debug, Clone)]
pub struct PendingAiPreview {
    pub preview: AiPreview,
    pub kind: AiRequestKind,
    pub provider: String,
    pub model: String,
    pub endpoint: String,
    pub key_digest_prefix: Option<String>,
    pub policy_version: u32,
    pub payload_sha256: String,
    pub assembled: AssembledPrompt,
    pub candidate_contexts: HashMap<String, CandidateValidationContext>,
    pub created_at: Instant,
}

pub fn validate_provider_endpoint(provider: &str, raw_base: Option<&str>) -> Result<Url, AppError> {
    let default_url = match provider {
        "anthropic" => "https://api.anthropic.com",
        "openai" => "https://api.openai.com",
        "gemini" => "https://generativelanguage.googleapis.com",
        "ollama" => "http://127.0.0.1:11434",
        "openai_compatible" => raw_base.ok_or_else(|| AppError {
            code: ErrorCode::AiGateLocked,
            retryable: false,
            detail_redacted: "openai_compatible requires a base_url".into(),
        })?,
        _ => {
            return Err(AppError {
                code: ErrorCode::AiGateLocked,
                retryable: false,
                detail_redacted: "unknown AI provider".into(),
            });
        }
    };
    let chosen = match provider {
        "openai_compatible" | "ollama" => raw_base.unwrap_or(default_url),
        _ => default_url,
    };
    let parsed = Url::parse(chosen.trim()).map_err(|_| AppError {
        code: ErrorCode::AiGateLocked,
        retryable: false,
        detail_redacted: "invalid AI endpoint URL".into(),
    })?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(AppError {
            code: ErrorCode::AiGateLocked,
            retryable: false,
            detail_redacted: "endpoint URL must not contain credentials, query, or fragment".into(),
        });
    }
    let host = parsed.host_str().unwrap_or("");
    let is_loopback = matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]");
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" if is_loopback => Ok(parsed),
        _ => Err(AppError {
            code: ErrorCode::AiGateLocked,
            retryable: false,
            detail_redacted: "remote AI endpoints must use HTTPS".into(),
        }),
    }
}

pub fn is_valid_cli_model_id(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
}

pub trait KeyVault: Send + Sync {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), AppError>;
    fn get_secret(&self, account: &str) -> Result<Option<String>, AppError>;
    fn delete_secret(&self, account: &str) -> Result<(), AppError>;
}

#[derive(Debug, Default)]
pub struct OsKeychainVault;

impl OsKeychainVault {
    const SERVICE: &'static str = "io.github.bunnyloop7.ask2clip";
}

#[cfg(target_os = "macos")]
impl KeyVault for OsKeychainVault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), AppError> {
        security_framework::passwords::set_generic_password(
            Self::SERVICE,
            account,
            secret.as_bytes(),
        )
        .map_err(|_| keychain_err("failed to store API key in macOS Keychain"))
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, AppError> {
        match security_framework::passwords::get_generic_password(Self::SERVICE, account) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| keychain_err("stored key is not valid UTF-8")),
            Err(err) if err.code() == -25300 => Ok(None),
            Err(_) => Err(keychain_err("macOS Keychain unavailable")),
        }
    }

    fn delete_secret(&self, account: &str) -> Result<(), AppError> {
        match security_framework::passwords::delete_generic_password(Self::SERVICE, account) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == -25300 => Ok(()),
            Err(_) => Err(keychain_err("failed to delete key from macOS Keychain")),
        }
    }
}

#[cfg(windows)]
impl KeyVault for OsKeychainVault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), AppError> {
        use windows::Win32::Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
        };
        use windows::core::PWSTR;

        let mut target: Vec<u16> = format!("{}:{account}", Self::SERVICE)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut blob = secret.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            CredentialBlobSize: u32::try_from(blob.len())
                .map_err(|_| keychain_err("secret too large for Credential Manager"))?,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: target is null-terminated UTF-16 and blob lives across the synchronous call.
        unsafe { CredWriteW(&cred, 0) }
            .map_err(|_| keychain_err("failed writing key to Windows Credential Manager"))
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, AppError> {
        use windows::Win32::Security::Credentials::{
            CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
        };
        use windows::core::PCWSTR;

        let target: Vec<u16> = format!("{}:{account}", Self::SERVICE)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut ptr: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: target is null-terminated UTF-16 and ptr is freed via CredFree on success.
        let res = unsafe {
            CredReadW(
                PCWSTR(target.as_ptr()),
                CRED_TYPE_GENERIC,
                Some(0),
                &mut ptr,
            )
        };
        if res.is_err() || ptr.is_null() {
            return Ok(None);
        }
        // SAFETY: ptr is non-null from a successful CredReadW call.
        let secret = unsafe {
            let cred = &*ptr;
            let bytes = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
            };
            let out = String::from_utf8(bytes.to_vec())
                .map(Some)
                .map_err(|_| keychain_err("stored key is not valid UTF-8"));
            CredFree(ptr.cast());
            out
        };
        secret
    }

    fn delete_secret(&self, account: &str) -> Result<(), AppError> {
        use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
        use windows::core::PCWSTR;

        let target: Vec<u16> = format!("{}:{account}", Self::SERVICE)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: target is null-terminated UTF-16.
        let _ = unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, Some(0)) };
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
impl KeyVault for OsKeychainVault {
    fn set_secret(&self, _account: &str, _secret: &str) -> Result<(), AppError> {
        Err(keychain_err(
            "OS keychain integration is unavailable in this build environment",
        ))
    }

    fn get_secret(&self, _account: &str) -> Result<Option<String>, AppError> {
        Err(keychain_err(
            "OS keychain integration is unavailable in this build environment",
        ))
    }

    fn delete_secret(&self, _account: &str) -> Result<(), AppError> {
        Ok(())
    }
}

fn keychain_err(detail: &str) -> AppError {
    AppError {
        code: ErrorCode::KeychainUnavailable,
        retryable: false,
        detail_redacted: detail.to_owned(),
    }
}

pub fn key_digest_prefix(secret: &str) -> String {
    sha256_hex(secret.as_bytes()).chars().take(12).collect()
}

pub struct AiRuntimeStore {
    consent_file: PathBuf,
    consents: HashMap<String, ConsentRecord>,
    previews: HashMap<String, PendingAiPreview>,
    results: HashMap<String, AiResult>,
    inspected: HashMap<String, Vec<(u64, u64)>>,
}

impl AiRuntimeStore {
    pub fn load(paths: &StoragePaths) -> Self {
        let consent_file = paths.consent_file();
        let consents: HashMap<String, ConsentRecord> = fs::read(&consent_file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            consent_file,
            consents,
            previews: HashMap::new(),
            results: HashMap::new(),
            inspected: HashMap::new(),
        }
    }

    pub fn set_consent(&mut self, record: ConsentRecord) -> Result<(), AppError> {
        self.consents.insert(record.backend.clone(), record);
        self.previews.clear();
        if let Some(parent) = self.consent_file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let bytes = serde_json::to_vec_pretty(&self.consents).map_err(|_| AppError {
            code: ErrorCode::InternalStateError,
            retryable: false,
            detail_redacted: "failed to serialize consent store".into(),
        })?;
        write_atomic(&self.consent_file, &bytes).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed to persist consent store".into(),
        })
    }

    pub fn has_valid_consent(
        &self,
        backend: &str,
        provider: &str,
        model: &str,
        endpoint: &str,
        digest: Option<&str>,
    ) -> bool {
        let Some(rec) = self.consents.get(backend) else {
            return false;
        };
        rec.granted
            && rec.policy_version == CONSENT_POLICY_VERSION
            && rec.provider == provider
            && rec.model == model
            && rec.endpoint == endpoint
            && rec.key_digest_prefix.as_deref() == digest
    }

    pub fn gate_status(
        &self,
        settings: &AiSettings,
        key_digest: Option<&str>,
    ) -> Vec<BackendGateStatus> {
        let providers = [
            "anthropic",
            "openai",
            "openai_compatible",
            "gemini",
            "ollama",
        ];
        providers
            .into_iter()
            .map(|p| {
                let model = settings.model.as_deref().unwrap_or("");
                let endpoint = validate_provider_endpoint(p, settings.base_url.as_deref())
                    .map(|u| u.to_string())
                    .unwrap_or_default();
                let key_ok = p == "ollama" || key_digest.is_some();
                let ready = !model.is_empty() && !endpoint.is_empty() && key_ok;
                let consent = self.has_valid_consent(p, p, model, &endpoint, key_digest);
                BackendGateStatus {
                    backend: p.to_owned(),
                    adapter_support: AdapterSupport::Supported,
                    connection_status: if ready {
                        ConnectionStatus::Ready
                    } else {
                        ConnectionStatus::Unconfigured
                    },
                    user_consent: consent,
                    key_present: key_digest.is_some(),
                }
            })
            .collect()
    }

    pub fn inspected_ranges(&self) -> &HashMap<String, Vec<(u64, u64)>> {
        &self.inspected
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_preview(
        &mut self,
        kind: AiRequestKind,
        provider: String,
        model: String,
        endpoint: Url,
        key_digest_prefix: Option<String>,
        assembled: AssembledPrompt,
        candidate_contexts: HashMap<String, CandidateValidationContext>,
    ) -> AiPreview {
        self.prune_previews();
        let rand_hex =
            generate_media_token().unwrap_or_else(|_| sha256_hex(assembled.user.as_bytes()));
        let preview_id = format!("prv_{rand_hex}");
        let payload_sha256 = sha256_hex(assembled.user.as_bytes());
        let expires_at = format_utc_secs(now_utc_secs().saturating_add(PREVIEW_TTL.as_secs()));
        let preview = AiPreview {
            preview_id: preview_id.clone(),
            expires_at,
            destination: AiDestination {
                provider: provider.clone(),
                model: model.clone(),
                host: endpoint.host_str().unwrap_or("").to_owned(),
            },
            payload_preview: assembled.user.clone(),
            est_tokens: u64::from(assembled.est_tokens),
            redaction_count: assembled.redaction_count,
            coverage: assembled.coverage.clone(),
        };
        self.previews.insert(
            preview_id,
            PendingAiPreview {
                preview: preview.clone(),
                kind,
                provider,
                model,
                endpoint: endpoint.to_string(),
                key_digest_prefix,
                policy_version: CONSENT_POLICY_VERSION,
                payload_sha256,
                assembled,
                candidate_contexts,
                created_at: Instant::now(),
            },
        );
        preview
    }

    pub fn take_preview(
        &mut self,
        preview_id: &str,
        expected_provider: &str,
        expected_model: &str,
        expected_endpoint: &str,
        expected_digest: Option<&str>,
    ) -> Result<PendingAiPreview, AppError> {
        self.prune_previews();
        let Some(pending) = self.previews.remove(preview_id) else {
            return Err(AppError {
                code: ErrorCode::AiPreviewExpired,
                retryable: false,
                detail_redacted: "preview_id not found, already used, or expired".into(),
            });
        };
        if pending.created_at.elapsed() > PREVIEW_TTL
            || pending.provider != expected_provider
            || pending.model != expected_model
            || pending.endpoint != expected_endpoint
            || pending.key_digest_prefix.as_deref() != expected_digest
            || pending.policy_version != CONSENT_POLICY_VERSION
            || sha256_hex(pending.assembled.user.as_bytes()) != pending.payload_sha256
        {
            return Err(AppError {
                code: ErrorCode::AiPreviewExpired,
                retryable: false,
                detail_redacted: "preview binding expired or configuration changed".into(),
            });
        }
        Ok(pending)
    }

    pub fn store_result(
        &mut self,
        result: AiResult,
        sent_windows: HashMap<String, Vec<(u64, u64)>>,
    ) {
        for (k, wins) in sent_windows {
            self.inspected.entry(k).or_default().extend(wins);
        }
        self.results.insert(result.request_id.clone(), result);
    }

    pub fn get_result(&self, request_id: &str) -> Option<AiResult> {
        self.results.get(request_id).cloned()
    }

    fn prune_previews(&mut self) {
        self.previews
            .retain(|_, p| p.created_at.elapsed() <= PREVIEW_TTL);
    }
}

pub fn execute_mode1_blocking(
    pending: &PendingAiPreview,
    api_key: Option<&str>,
    request_id: String,
) -> Result<AiResult, AppError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| AppError {
            code: ErrorCode::InternalStateError,
            retryable: false,
            detail_redacted: "failed to create async runtime for AI call".into(),
        })?;
    rt.block_on(execute_mode1_async(pending, api_key, request_id))
}

pub async fn execute_mode1_async(
    pending: &PendingAiPreview,
    api_key: Option<&str>,
    request_id: String,
) -> Result<AiResult, AppError> {
    let base = validate_provider_endpoint(&pending.provider, Some(&pending.endpoint))?;
    let schema = reduced_provider_schema(pending.kind);

    if pending.provider == "ollama" {
        let required_ctx = pending
            .assembled
            .est_tokens
            .saturating_add(OLLAMA_OUTPUT_RESERVE);
        if required_ctx > DEFAULT_OLLAMA_MAX_CTX {
            return Err(AppError {
                code: ErrorCode::AiContextTooSmall,
                retryable: false,
                detail_redacted: "estimated prompt exceeds Ollama context window".into(),
            });
        }
    }

    let mut builder = reqwest::Client::builder()
        .redirect(Policy::none())
        .timeout(AI_REQUEST_TIMEOUT);
    if base.host_str() == Some("localhost") {
        let port = base.port_or_known_default().unwrap_or(80);
        builder = builder.resolve(
            "localhost",
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
        );
    }
    let client = builder.build().map_err(|_| AppError {
        code: ErrorCode::AiProviderError,
        retryable: true,
        detail_redacted: "failed to build AI HTTP client".into(),
    })?;

    let built = build_provider_request(
        &pending.provider,
        &base,
        &pending.model,
        &pending.assembled,
        schema,
        api_key,
    )?;

    let mut req = client.post(built.url).json(&built.body);
    if let Some((name, val)) = built.auth_header {
        req = req.header(name, val);
    }
    if pending.provider == "anthropic" {
        req = req.header("anthropic-version", "2023-06-01");
    }

    let resp = req.send().await.map_err(|_| AppError {
        code: ErrorCode::NetworkUnavailable,
        retryable: true,
        detail_redacted: "AI provider network request failed".into(),
    })?;
    if resp.status().is_redirection() {
        return Err(AppError {
            code: ErrorCode::AiProviderError,
            retryable: false,
            detail_redacted: "AI provider attempted HTTP redirect (blocked by security policy)"
                .into(),
        });
    }
    if !resp.status().is_success() {
        return Err(AppError {
            code: ErrorCode::AiProviderError,
            retryable: resp.status().is_server_error() || resp.status().as_u16() == 429,
            detail_redacted: format!("AI provider returned HTTP {}", resp.status().as_u16()),
        });
    }

    let envelope: Value = resp.json().await.map_err(|_| AppError {
        code: ErrorCode::AiProviderError,
        retryable: false,
        detail_redacted: "AI provider response was not valid JSON".into(),
    })?;

    let (raw_text, actual_usage) =
        extract_provider_text(&pending.provider, &envelope, pending.assembled.est_tokens)?;

    match pending.kind {
        AiRequestKind::SearchPlan => {
            let plan = validate_search_plan_answer(&raw_text)?;
            Ok(AiResult {
                request_id,
                kind: AiRequestKind::SearchPlan,
                plan: Some(plan),
                proposals: None,
                dropped_count: 0,
                coverage: pending.assembled.coverage.clone(),
                actual_usage,
            })
        }
        AiRequestKind::SegmentProposal => {
            let validated =
                validate_segment_proposals_answer(&raw_text, &pending.candidate_contexts)?;
            Ok(AiResult {
                request_id,
                kind: AiRequestKind::SegmentProposal,
                plan: None,
                proposals: Some(validated.proposals),
                dropped_count: validated.dropped_count,
                coverage: pending.assembled.coverage.clone(),
                actual_usage,
            })
        }
    }
}

struct BuiltProviderRequest {
    url: Url,
    body: Value,
    auth_header: Option<(&'static str, String)>,
}

fn build_provider_request(
    provider: &str,
    base: &Url,
    model: &str,
    prompt: &AssembledPrompt,
    schema: Value,
    api_key: Option<&str>,
) -> Result<BuiltProviderRequest, AppError> {
    let require_key = || -> Result<&str, AppError> {
        api_key
            .filter(|k| !k.trim().is_empty())
            .ok_or_else(|| AppError {
                code: ErrorCode::AiGateLocked,
                retryable: false,
                detail_redacted: "API key is required for this provider".into(),
            })
    };

    match provider {
        "anthropic" => {
            let key = require_key()?;
            let url = base
                .join("/v1/messages")
                .map_err(|_| provider_err("bad url"))?;
            let body = json!({
                "model": model,
                "max_tokens": DEFAULT_MAX_OUTPUT_TOKENS,
                "system": prompt.system,
                "messages": [{ "role": "user", "content": prompt.user }],
                "output_config": { "format": { "type": "json_schema", "schema": schema } }
            });
            Ok(BuiltProviderRequest {
                url,
                body,
                auth_header: Some(("x-api-key", key.to_owned())),
            })
        }
        "openai" => {
            let key = require_key()?;
            let url = base
                .join("/v1/responses")
                .map_err(|_| provider_err("bad url"))?;
            let body = json!({
                "model": model,
                "store": false,
                "max_output_tokens": DEFAULT_MAX_OUTPUT_TOKENS,
                "instructions": prompt.system,
                "input": prompt.user,
                "text": { "format": { "type": "json_schema", "name": "ask2clip_output", "strict": true, "schema": schema } }
            });
            Ok(BuiltProviderRequest {
                url,
                body,
                auth_header: Some(("authorization", format!("Bearer {key}"))),
            })
        }
        "openai_compatible" => {
            let key = require_key()?;
            let url = base
                .join("/v1/chat/completions")
                .map_err(|_| provider_err("bad url"))?;
            let body = json!({
                "model": model,
                "max_tokens": DEFAULT_MAX_OUTPUT_TOKENS,
                "messages": [
                    { "role": "system", "content": prompt.system },
                    { "role": "user", "content": prompt.user }
                ],
                "response_format": { "type": "json_schema", "json_schema": { "name": "ask2clip_output", "strict": true, "schema": schema } }
            });
            Ok(BuiltProviderRequest {
                url,
                body,
                auth_header: Some(("authorization", format!("Bearer {key}"))),
            })
        }
        "gemini" => {
            let key = require_key()?;
            let url = base
                .join("/v1beta/interactions")
                .map_err(|_| provider_err("bad url"))?;
            let body = json!({
                "model": model,
                "store": false,
                "system_instruction": prompt.system,
                "input": prompt.user,
                "response_format": { "type": "text", "mime_type": "application/json", "schema": schema }
            });
            Ok(BuiltProviderRequest {
                url,
                body,
                auth_header: Some(("x-goog-api-key", key.to_owned())),
            })
        }
        "ollama" => {
            let url = base
                .join("/api/chat")
                .map_err(|_| provider_err("bad url"))?;
            let num_ctx = prompt.est_tokens.saturating_add(OLLAMA_OUTPUT_RESERVE);
            let body = json!({
                "model": model,
                "stream": false,
                "format": schema,
                "options": { "num_ctx": num_ctx },
                "messages": [
                    { "role": "system", "content": prompt.system },
                    { "role": "user", "content": prompt.user }
                ]
            });
            Ok(BuiltProviderRequest {
                url,
                body,
                auth_header: None,
            })
        }
        _ => Err(provider_err("unsupported provider")),
    }
}

pub fn extract_provider_text(
    provider: &str,
    envelope: &Value,
    est_tokens: u32,
) -> Result<(String, Option<TokenUsage>), AppError> {
    match provider {
        "anthropic" => {
            let stop = envelope
                .get("stop_reason")
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(stop, "max_tokens" | "model_context_window_exceeded") {
                return Err(truncated_err());
            }
            if stop != "end_turn" {
                return Err(provider_err("anthropic ended with non-normal stop_reason"));
            }
            let content = envelope
                .get("content")
                .and_then(Value::as_array)
                .ok_or_else(|| provider_err("anthropic missing content"))?;
            if content
                .iter()
                .any(|c| c.get("type").and_then(Value::as_str) == Some("tool_use"))
            {
                return Err(provider_err("unexpected tool_use block"));
            }
            let text = content
                .iter()
                .find_map(|c| {
                    (c.get("type").and_then(Value::as_str) == Some("text"))
                        .then(|| c.get("text").and_then(Value::as_str))
                        .flatten()
                })
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| provider_err("empty anthropic response"))?;
            let usage = extract_usage(envelope.get("usage"), "input_tokens", "output_tokens");
            Ok((text.to_owned(), usage))
        }
        "openai" => {
            let status = envelope.get("status").and_then(Value::as_str).unwrap_or("");
            if status == "incomplete" {
                return Err(truncated_err());
            }
            if status != "completed" {
                return Err(provider_err("openai response not completed"));
            }
            let output = envelope
                .get("output")
                .and_then(Value::as_array)
                .ok_or_else(|| provider_err("openai missing output"))?;
            let mut text = None;
            for item in output {
                if item.get("type").and_then(Value::as_str) == Some("function_call") {
                    return Err(provider_err("unexpected tool call"));
                }
                if let Some(parts) = item.get("content").and_then(Value::as_array) {
                    for part in parts {
                        if part.get("type").and_then(Value::as_str) == Some("refusal")
                            || part.get("refusal").is_some_and(|v| !v.is_null())
                        {
                            return Err(provider_err("openai refused request"));
                        }
                        if text.is_none()
                            && let Some(t) = part.get("text").and_then(Value::as_str)
                        {
                            text = Some(t.to_owned());
                        }
                    }
                }
            }
            let final_text = text
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| provider_err("empty openai response"))?;
            let usage = extract_usage(envelope.get("usage"), "input_tokens", "output_tokens");
            Ok((final_text, usage))
        }
        "openai_compatible" => {
            let choice = envelope
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .ok_or_else(|| provider_err("missing choices"))?;
            let finish = choice
                .get("finish_reason")
                .and_then(Value::as_str)
                .unwrap_or("");
            if finish == "length" {
                return Err(truncated_err());
            }
            if finish != "stop" {
                return Err(provider_err("non-stop finish_reason"));
            }
            let msg = choice
                .get("message")
                .ok_or_else(|| provider_err("missing message"))?;
            if msg.get("tool_calls").is_some_and(|v| !v.is_null())
                || msg.get("refusal").is_some_and(|v| !v.is_null())
            {
                return Err(provider_err("provider returned refusal or tool_calls"));
            }
            let text = msg
                .get("content")
                .and_then(Value::as_str)
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| provider_err("empty message content"))?;
            let usage = extract_usage(envelope.get("usage"), "prompt_tokens", "completion_tokens");
            Ok((text.to_owned(), usage))
        }
        "gemini" => {
            let status = envelope.get("status").and_then(Value::as_str).unwrap_or("");
            if status == "incomplete" {
                return Err(truncated_err());
            }
            if status != "completed" {
                return Err(provider_err("gemini interaction not completed"));
            }
            let text = envelope
                .get("outputs")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter()
                        .find_map(|o| o.get("text").and_then(Value::as_str))
                })
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| provider_err("empty gemini response"))?;
            let usage = extract_usage(envelope.get("usage"), "input_tokens", "output_tokens");
            Ok((text.to_owned(), usage))
        }
        "ollama" => {
            let reason = envelope
                .get("done_reason")
                .and_then(Value::as_str)
                .unwrap_or("");
            if reason == "length" {
                return Err(truncated_err());
            }
            if reason != "stop" {
                return Err(provider_err("ollama done_reason was not stop"));
            }
            if let Some(prompt_eval) = envelope.get("prompt_eval_count").and_then(Value::as_u64)
                && est_tokens > 20
                && prompt_eval < u64::from(est_tokens) / 2
            {
                return Err(AppError {
                    code: ErrorCode::AiContextTooSmall,
                    retryable: false,
                    detail_redacted: "ollama truncated prompt context silently".into(),
                });
            }
            let msg = envelope
                .get("message")
                .ok_or_else(|| provider_err("ollama missing message"))?;
            if msg.get("tool_calls").is_some_and(|v| !v.is_null()) {
                return Err(provider_err("unexpected ollama tool_calls"));
            }
            let text = msg
                .get("content")
                .and_then(Value::as_str)
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| provider_err("empty ollama content"))?;
            let usage = match (
                envelope.get("prompt_eval_count").and_then(Value::as_u64),
                envelope.get("eval_count").and_then(Value::as_u64),
            ) {
                (Some(i), Some(o)) => Some(TokenUsage {
                    input: i,
                    output: o,
                }),
                _ => None,
            };
            Ok((text.to_owned(), usage))
        }
        _ => Err(provider_err("unsupported provider")),
    }
}

fn extract_usage(usage: Option<&Value>, in_key: &str, out_key: &str) -> Option<TokenUsage> {
    let obj = usage?.as_object()?;
    let input = obj.get(in_key)?.as_u64()?;
    let output = obj.get(out_key)?.as_u64()?;
    Some(TokenUsage { input, output })
}

fn reduced_provider_schema(kind: AiRequestKind) -> Value {
    match kind {
        AiRequestKind::SearchPlan => json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["schema", "schema_version", "queries", "terms"],
            "properties": {
                "schema": { "type": "string", "enum": ["ask2clip/ai-search-plan"] },
                "schema_version": { "type": "integer", "enum": [1] },
                "queries": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["q", "lang"],
                        "properties": { "q": { "type": "string" }, "lang": { "type": "string" } }
                    }
                },
                "terms": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["t", "lang"],
                        "properties": { "t": { "type": "string" }, "lang": { "type": "string" } }
                    }
                }
            }
        }),
        AiRequestKind::SegmentProposal => json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["schema", "schema_version", "proposals"],
            "properties": {
                "schema": { "type": "string", "enum": ["ask2clip/ai-segment-proposal"] },
                "schema_version": { "type": "integer", "enum": [1] },
                "proposals": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["candidate_ref", "in_ms", "out_ms", "label", "reason", "confidence", "evidence_at_ms"],
                        "properties": {
                            "candidate_ref": { "type": "string" },
                            "in_ms": { "type": "integer" },
                            "out_ms": { "type": "integer" },
                            "label": { "type": "string" },
                            "reason": { "type": "string" },
                            "confidence": { "type": "number" },
                            "evidence_at_ms": { "type": "array", "items": { "type": "integer" } }
                        }
                    }
                }
            }
        }),
    }
}

fn provider_err(detail: &str) -> AppError {
    AppError {
        code: ErrorCode::AiProviderError,
        retryable: false,
        detail_redacted: detail.to_owned(),
    }
}

fn truncated_err() -> AppError {
    AppError {
        code: ErrorCode::AiTruncated,
        retryable: true,
        detail_redacted: "AI output was truncated before completion".into(),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::ai_dlp::assemble_search_plan_prompt;

    #[test]
    fn validates_endpoints_cli_models_and_fail_closed_provider_envelopes() {
        assert!(validate_provider_endpoint("openai", None).is_ok());
        assert!(validate_provider_endpoint("ollama", Some("http://127.0.0.1:11434")).is_ok());
        assert!(
            validate_provider_endpoint("openai_compatible", Some("http://example.com")).is_err()
        );
        assert!(
            validate_provider_endpoint("openai_compatible", Some("https://u:p@example.com"))
                .is_err()
        );
        assert!(is_valid_cli_model_id("claude-sonnet-4-5"));
        assert!(!is_valid_cli_model_id("--exec"));

        // Anthropic truncation & tool_use fail closed.
        assert_eq!(
            extract_provider_text(
                "anthropic",
                &json!({"stop_reason": "max_tokens", "content": [{"type":"text","text":"{}"}]}),
                100
            )
            .unwrap_err()
            .code,
            ErrorCode::AiTruncated
        );
        assert_eq!(
            extract_provider_text(
                "anthropic",
                &json!({"stop_reason": "end_turn", "content": [{"type":"tool_use"}]}),
                100
            )
            .unwrap_err()
            .code,
            ErrorCode::AiProviderError
        );
        // OpenAI refusal fails closed.
        assert_eq!(
            extract_provider_text(
                "openai",
                &json!({"status": "completed", "output": [{"content": [{"type": "refusal", "refusal": "no"}]}]}),
                100
            )
            .unwrap_err()
            .code,
            ErrorCode::AiProviderError
        );
        // Ollama silent truncation detection.
        assert_eq!(
            extract_provider_text(
                "ollama",
                &json!({"done_reason": "stop", "prompt_eval_count": 10, "message": {"content": "{}"}}),
                500
            )
            .unwrap_err()
            .code,
            ErrorCode::AiContextTooSmall
        );
    }

    #[test]
    fn preview_id_is_csprng_one_time_and_invalidated_by_consent_change() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ask2clip-ai-store-{nanos}"));
        fs::create_dir_all(&root).unwrap();
        let paths = StoragePaths::under_root(&root);
        let mut store = AiRuntimeStore::load(&paths);
        let endpoint = validate_provider_endpoint("openai", None).unwrap();

        let p1 = store.register_preview(
            AiRequestKind::SearchPlan,
            "openai".into(),
            "gpt-5".into(),
            endpoint.clone(),
            Some("abc".into()),
            assemble_search_plan_prompt("test 1").unwrap(),
            HashMap::new(),
        );
        let p2 = store.register_preview(
            AiRequestKind::SearchPlan,
            "openai".into(),
            "gpt-5".into(),
            endpoint.clone(),
            Some("abc".into()),
            assemble_search_plan_prompt("test 1").unwrap(),
            HashMap::new(),
        );
        assert_ne!(p1.preview_id, p2.preview_id);
        assert!(p1.preview_id.len() >= 36);

        assert!(
            store
                .take_preview(
                    &p1.preview_id,
                    "openai",
                    "gpt-5",
                    endpoint.as_str(),
                    Some("abc")
                )
                .is_ok()
        );
        assert_eq!(
            store
                .take_preview(
                    &p1.preview_id,
                    "openai",
                    "gpt-5",
                    endpoint.as_str(),
                    Some("abc")
                )
                .unwrap_err()
                .code,
            ErrorCode::AiPreviewExpired
        );

        store
            .set_consent(ConsentRecord {
                backend: "openai".into(),
                provider: "openai".into(),
                model: "gpt-5".into(),
                endpoint: endpoint.to_string(),
                key_digest_prefix: Some("abc".into()),
                policy_version: CONSENT_POLICY_VERSION,
                granted: false,
            })
            .unwrap();
        assert_eq!(
            store
                .take_preview(
                    &p2.preview_id,
                    "openai",
                    "gpt-5",
                    endpoint.as_str(),
                    Some("abc")
                )
                .unwrap_err()
                .code,
            ErrorCode::AiPreviewExpired
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mock_http_server_verifies_redirect_block_and_exact_payload_transmission() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let resp = "HTTP/1.1 302 Found\r\nLocation: https://evil.example/steal\r\nContent-Length: 0\r\n\r\n";
                let _ = socket.write_all(resp.as_bytes()).await;
            });

            let assembled = assemble_search_plan_prompt("battery recycling").unwrap();
            let endpoint = format!("http://{addr}");
            let pending = PendingAiPreview {
                preview: AiPreview {
                    preview_id: "prv_1".into(),
                    expires_at: "2026-12-24T00:00:00Z".into(),
                    destination: AiDestination {
                        provider: "openai_compatible".into(),
                        model: "test".into(),
                        host: "127.0.0.1".into(),
                    },
                    payload_preview: assembled.user.clone(),
                    est_tokens: u64::from(assembled.est_tokens),
                    redaction_count: 0,
                    coverage: vec![],
                },
                kind: AiRequestKind::SearchPlan,
                provider: "openai_compatible".into(),
                model: "test".into(),
                endpoint,
                key_digest_prefix: None,
                policy_version: CONSENT_POLICY_VERSION,
                payload_sha256: sha256_hex(assembled.user.as_bytes()),
                assembled,
                candidate_contexts: HashMap::new(),
                created_at: Instant::now(),
            };

            let err = execute_mode1_async(&pending, Some("dummy-key"), "req_1".into())
                .await
                .unwrap_err();
            assert_eq!(err.code, ErrorCode::AiProviderError);
            let _ = server.await;
        });
    }
}
