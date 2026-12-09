use std::borrow::Cow;

use http::{HeaderMap, StatusCode};

#[derive(Debug)]
pub struct RpcOutput {
    pub data: Cow<'static, [u8]>, // 载荷，中性命名，不叫 body
    pub http: Option<HttpInfo>,   // 仅 HTTP 需要的附加信息，tauri/SSE 留 None
    /// MIME type of `data`, as a compile-time constant from the codec.
    /// Transports set this header directly without the handler having to
    /// build a `HeaderMap` (which allocates on first insert).
    pub content_type: Option<&'static str>,
}

#[derive(Debug, Default)]
pub struct HttpInfo {
    pub status: Option<StatusCode>, // None → 传输默认 200
    pub headers: Option<HeaderMap>, // None → 只用 content_type
}

impl RpcOutput {
    /// A plain output with default HTTP status (200) and no extra headers.
    pub fn ok(data: impl Into<Cow<'static, [u8]>>) -> Self {
        RpcOutput {
            data: data.into(),
            http: None,
            content_type: None,
        }
    }

    /// Set the codec's content type (a `&'static str`, no allocation).
    pub fn with_content_type(mut self, content_type: &'static str) -> Self {
        self.content_type = Some(content_type);
        self
    }

    /// Set an explicit HTTP status code (keeps any previously set headers).
    pub fn with_status(mut self, status: StatusCode) -> Self {
        self.http.get_or_insert_with(HttpInfo::default).status = Some(status);
        self
    }

    /// Set an explicit response header (keeps any previously set status).
    pub fn header(mut self, key: http::HeaderName, value: http::HeaderValue) -> Self {
        let info = self.http.get_or_insert_with(HttpInfo::default);
        info.headers
            .get_or_insert_with(HeaderMap::new)
            .append(key, value);
        self
    }

    /// Convenience form accepting `&'static str` for both name and value.
    pub fn header_str(self, key: &'static str, value: &'static str) -> Self {
        self.header(
            http::HeaderName::from_static(key),
            http::HeaderValue::from_static(value),
        )
    }
}

impl HttpInfo {
    pub fn default() -> Self {
        HttpInfo {
            status: None,
            headers: None,
        }
    }
}
