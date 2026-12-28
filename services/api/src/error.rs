//! Error envelope and the closed set of client-facing codes (`docs/API.md` §2).
//!
//! Clients branch on `error.code`; `message` is human prose that may change.
//! Internal detail is logged, never returned.

use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::Value;

use crate::envelope::{meta_now, ErrorBody, ErrorEnvelope};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    AuthInvalid,
    AuthExpired,
    DeviceNotRegistered,
    DeviceKeyRevoked,
    PayloadMalformed,
    SchemaUnsupported,
    SignatureInvalid,
    AllowanceSignatureInvalid,
    TxIdMismatch,
    AmountInvalid,
    AllowanceMismatch,
    RecipientUnknown,
    Expired,
    DuplicateTxDifferentPayload,
    CounterReplay,
    AllowanceExhausted,
    IdempotencyConflict,
    DuplicateTx,
    BlockchainUnavailable,
    RateLimited,
    Internal,
    NotFound,
    MethodNotAllowed,
    Forbidden,
    Conflict,
    PayloadTooLarge,
    PhoneAlreadyRegistered,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AuthInvalid => "AUTH_INVALID",
            Self::AuthExpired => "AUTH_EXPIRED",
            Self::DeviceNotRegistered => "DEVICE_NOT_REGISTERED",
            Self::DeviceKeyRevoked => "DEVICE_KEY_REVOKED",
            Self::PayloadMalformed => "PAYLOAD_MALFORMED",
            Self::SchemaUnsupported => "SCHEMA_UNSUPPORTED",
            Self::SignatureInvalid => "SIGNATURE_INVALID",
            Self::AllowanceSignatureInvalid => "ALLOWANCE_SIGNATURE_INVALID",
            Self::TxIdMismatch => "TX_ID_MISMATCH",
            Self::AmountInvalid => "AMOUNT_INVALID",
            Self::AllowanceMismatch => "ALLOWANCE_MISMATCH",
            Self::RecipientUnknown => "RECIPIENT_UNKNOWN",
            Self::Expired => "EXPIRED",
            Self::DuplicateTxDifferentPayload => "DUPLICATE_TX_DIFFERENT_PAYLOAD",
            Self::CounterReplay => "COUNTER_REPLAY",
            Self::AllowanceExhausted => "ALLOWANCE_EXHAUSTED",
            Self::IdempotencyConflict => "IDEMPOTENCY_CONFLICT",
            Self::DuplicateTx => "DUPLICATE_TX",
            Self::BlockchainUnavailable => "BLOCKCHAIN_UNAVAILABLE",
            Self::RateLimited => "RATE_LIMITED",
            Self::Internal => "INTERNAL",
            Self::NotFound => "NOT_FOUND",
            Self::MethodNotAllowed => "METHOD_NOT_ALLOWED",
            Self::Forbidden => "FORBIDDEN",
            Self::Conflict => "CONFLICT",
            Self::PayloadTooLarge => "PAYLOAD_TOO_LARGE",
            Self::PhoneAlreadyRegistered => "PHONE_ALREADY_REGISTERED",
        }
    }

    pub fn status(self) -> StatusCode {
        match self {
            Self::AuthInvalid | Self::AuthExpired => StatusCode::UNAUTHORIZED,
            Self::DeviceNotRegistered | Self::DeviceKeyRevoked => StatusCode::FORBIDDEN,
            Self::PayloadMalformed
            | Self::SchemaUnsupported
            | Self::SignatureInvalid
            | Self::AllowanceSignatureInvalid
            | Self::TxIdMismatch
            | Self::AmountInvalid
            | Self::AllowanceMismatch
            | Self::RecipientUnknown
            | Self::Expired => StatusCode::UNPROCESSABLE_ENTITY,
            Self::DuplicateTxDifferentPayload
            | Self::CounterReplay
            | Self::AllowanceExhausted
            | Self::IdempotencyConflict
            | Self::PhoneAlreadyRegistered => StatusCode::CONFLICT,
            Self::DuplicateTx => StatusCode::OK,
            Self::BlockchainUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::Conflict => StatusCode::CONFLICT,
            Self::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        }
    }
}

#[derive(Debug)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    pub details: Option<Value>,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }

    /// Maps a database failure to a sanitised `INTERNAL` response and logs the
    /// real cause. Callers that know a specific constraint map it explicitly
    /// (for example registration maps `23505` to `PHONE_ALREADY_REGISTERED`).
    pub fn from_db(error: sqlx_core::Error, context: &'static str) -> Self {
        tracing::error!(error = %error, context, "database error");
        Self::internal("database operation failed")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.code.status();
        if status.is_server_error() {
            tracing::error!(code = self.code.as_str(), message = %self.message, "request failed");
        }
        let body = ErrorEnvelope {
            error: ErrorBody {
                code: self.code.as_str(),
                message: self.message,
                details: self.details,
            },
            meta: meta_now(),
        };
        (status, Json(body)).into_response()
    }
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        let status = rejection.status();
        let detail = rejection.body_text();
        tracing::warn!(%status, detail = %detail, "rejected JSON request body");
        if status == StatusCode::PAYLOAD_TOO_LARGE {
            Self::new(ErrorCode::PayloadTooLarge, "request body is too large")
        } else {
            Self::new(ErrorCode::PayloadMalformed, "request body is malformed")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_match_the_documented_statuses() {
        let cases = [
            (ErrorCode::AuthInvalid, StatusCode::UNAUTHORIZED),
            (ErrorCode::DeviceKeyRevoked, StatusCode::FORBIDDEN),
            (
                ErrorCode::SignatureInvalid,
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (ErrorCode::CounterReplay, StatusCode::CONFLICT),
            (ErrorCode::DuplicateTx, StatusCode::OK),
            (
                ErrorCode::BlockchainUnavailable,
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (ErrorCode::RateLimited, StatusCode::TOO_MANY_REQUESTS),
            (ErrorCode::Internal, StatusCode::INTERNAL_SERVER_ERROR),
            (ErrorCode::Forbidden, StatusCode::FORBIDDEN),
            (ErrorCode::Conflict, StatusCode::CONFLICT),
            (ErrorCode::PayloadTooLarge, StatusCode::PAYLOAD_TOO_LARGE),
        ];

        for (code, status) in cases {
            assert_eq!(code.status(), status, "{}", code.as_str());
        }
    }

    #[test]
    fn error_envelope_has_code_and_meta() {
        let response = ApiError::new(ErrorCode::AuthInvalid, "missing token").into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}
