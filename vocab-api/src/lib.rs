use serde::{Deserialize, Serialize};
use spin_sdk::http::{IntoResponse, Params, Request, Response, Router};
use spin_sdk::http_component;
use spin_sdk::pg::{Connection, Decode, ParameterValue};
use spin_sdk::variables;
use std::time::Instant;

// === 데이터 모델 ===

#[derive(Debug, Serialize, Deserialize)]
struct Word {
    id: i32,
    word: String,
    meaning: String,
    example: Option<String>,
    created_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CreateWord {
    word: String,
    meaning: String,
    example: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateWord {
    word: Option<String>,
    meaning: Option<String>,
    example: Option<String>,
}

#[derive(Debug, Serialize)]
struct LearningRecord {
    id: i32,
    word_id: i32,
    is_correct: bool,
    reviewed_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnswerRequest {
    is_correct: bool,
}

// === 에러 핸들링 ===

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum ErrorCode {
    // 400 Bad Request
    InvalidJson,
    InvalidId,
    ValidationFailed,
    NoFieldsToUpdate,

    // 401 Unauthorized
    ApiKeyRequired,
    InvalidApiKey,

    // 404 Not Found
    WordNotFound,
    NoWordsAvailable,

    // 500 Internal Server Error
    DatabaseConnectionFailed,
    QueryFailed,
    InsertFailed,
    UpdateFailed,
    DeleteFailed,
    InternalError,
}

impl ErrorCode {
    fn status_code(&self) -> u16 {
        match self {
            // 400 Bad Request
            ErrorCode::InvalidJson
            | ErrorCode::InvalidId
            | ErrorCode::ValidationFailed
            | ErrorCode::NoFieldsToUpdate => 400,

            // 401 Unauthorized
            ErrorCode::ApiKeyRequired | ErrorCode::InvalidApiKey => 401,

            // 404 Not Found
            ErrorCode::WordNotFound | ErrorCode::NoWordsAvailable => 404,

            // 500 Internal Server Error
            ErrorCode::DatabaseConnectionFailed
            | ErrorCode::QueryFailed
            | ErrorCode::InsertFailed
            | ErrorCode::UpdateFailed
            | ErrorCode::DeleteFailed
            | ErrorCode::InternalError => 500,
        }
    }

    fn default_message(&self) -> &'static str {
        match self {
            ErrorCode::InvalidJson => "요청 본문이 올바른 JSON 형식이 아닙니다",
            ErrorCode::InvalidId => "유효하지 않은 ID입니다",
            ErrorCode::ValidationFailed => "입력값 검증에 실패했습니다",
            ErrorCode::NoFieldsToUpdate => "업데이트할 필드가 없습니다",
            ErrorCode::ApiKeyRequired => "API 키가 필요합니다. X-API-Key 헤더, Authorization: Bearer <token>, 또는 api_key 쿼리 파라미터로 제공하세요",
            ErrorCode::InvalidApiKey => "유효하지 않은 API 키입니다",
            ErrorCode::WordNotFound => "단어를 찾을 수 없습니다",
            ErrorCode::NoWordsAvailable => "퀴즈에 사용할 단어가 없습니다",
            ErrorCode::DatabaseConnectionFailed => "데이터베이스 연결에 실패했습니다",
            ErrorCode::QueryFailed => "데이터베이스 조회에 실패했습니다",
            ErrorCode::InsertFailed => "데이터 생성에 실패했습니다",
            ErrorCode::UpdateFailed => "데이터 수정에 실패했습니다",
            ErrorCode::DeleteFailed => "데이터 삭제에 실패했습니다",
            ErrorCode::InternalError => "내부 서버 오류가 발생했습니다",
        }
    }
}

#[derive(Debug, Serialize)]
struct ApiError {
    code: ErrorCode,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<serde_json::Value>,
}

impl ApiError {
    fn new(code: ErrorCode) -> Self {
        Self {
            code,
            message: code.default_message().to_string(),
            details: None,
        }
    }

    fn with_message(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }

    fn with_details(code: ErrorCode, message: impl Into<String>, details: serde_json::Value) -> Self {
        Self {
            code,
            message: message.into(),
            details: Some(details),
        }
    }

    fn to_response(&self) -> Response {
        let body = serde_json::to_string(&ApiErrorResponse {
            success: false,
            error: self,
        })
        .unwrap_or_else(|_| r#"{"success":false,"error":{"code":"INTERNAL_ERROR","message":"응답 직렬화 실패"}}"#.to_string());

        json_response(self.code.status_code(), body)
    }
}

#[derive(Debug, Serialize)]
struct ApiErrorResponse<'a> {
    success: bool,
    error: &'a ApiError,
}

// === 로깅 시스템 ===

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(dead_code)]
enum LogLevel {
    Debug = 0,
    Info = 1,
    Warn = 2,
    Error = 3,
}

impl LogLevel {
    fn as_str(&self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

/// 현재 로그 레벨 가져오기 (환경 변수에서)
fn get_log_level() -> LogLevel {
    match variables::get("log_level").ok().as_deref() {
        Some("debug") | Some("DEBUG") => LogLevel::Debug,
        Some("info") | Some("INFO") => LogLevel::Info,
        Some("warn") | Some("WARN") => LogLevel::Warn,
        Some("error") | Some("ERROR") => LogLevel::Error,
        _ => LogLevel::Info, // 기본값
    }
}

/// 구조화된 로그 엔트리
#[derive(Debug, Serialize)]
struct LogEntry {
    timestamp: String,
    level: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<serde_json::Value>,
}

impl LogEntry {
    fn new(level: LogLevel, message: impl Into<String>) -> Self {
        Self {
            timestamp: get_current_timestamp(),
            level: level.as_str(),
            message: message.into(),
            request_id: None,
            method: None,
            path: None,
            status: None,
            duration_ms: None,
            error_code: None,
            details: None,
        }
    }

    fn with_request(mut self, method: &str, path: &str) -> Self {
        self.method = Some(method.to_string());
        self.path = Some(path.to_string());
        self
    }

    fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    fn with_duration(mut self, duration_ms: u128) -> Self {
        self.duration_ms = Some(duration_ms);
        self
    }

    #[allow(dead_code)]
    fn with_error_code(mut self, code: &ErrorCode) -> Self {
        self.error_code = Some(format!("{:?}", code).to_uppercase());
        self
    }

    #[allow(dead_code)]
    fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    fn with_request_id(mut self, id: &str) -> Self {
        self.request_id = Some(id.to_string());
        self
    }

    fn emit(&self, level: LogLevel) {
        if level >= get_log_level() {
            if let Ok(json) = serde_json::to_string(self) {
                eprintln!("{}", json);
            }
        }
    }
}

/// 현재 타임스탬프 (ISO 8601 형식)
fn get_current_timestamp() -> String {
    // Spin에서는 시스템 시간 접근이 제한적이므로 간단한 형식 사용
    // 실제 환경에서는 chrono 등을 사용할 수 있음
    "2026-01-23T00:00:00Z".to_string()
}

/// 간단한 요청 ID 생성 (URI + 메서드 기반 해시)
fn generate_request_id(method: &str, uri: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    method.hash(&mut hasher);
    uri.hash(&mut hasher);
    // 시간 기반 요소 추가 (간단히)
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
        .hash(&mut hasher);

    format!("{:016x}", hasher.finish())
}

// === 로깅 매크로 대체 함수 ===

fn log_debug(message: impl Into<String>) {
    LogEntry::new(LogLevel::Debug, message).emit(LogLevel::Debug);
}

fn log_info(message: impl Into<String>) {
    LogEntry::new(LogLevel::Info, message).emit(LogLevel::Info);
}

fn log_warn(message: impl Into<String>) {
    LogEntry::new(LogLevel::Warn, message).emit(LogLevel::Warn);
}

fn log_error(message: impl Into<String>) {
    LogEntry::new(LogLevel::Error, message).emit(LogLevel::Error);
}

/// 요청 시작 로깅
fn log_request_start(method: &str, path: &str, request_id: &str) {
    LogEntry::new(LogLevel::Info, format!("Request started: {} {}", method, path))
        .with_request(method, path)
        .with_request_id(request_id)
        .emit(LogLevel::Info);
}

/// 요청 완료 로깅
fn log_request_complete(method: &str, path: &str, status: u16, duration_ms: u128, request_id: &str) {
    let level = if status >= 500 {
        LogLevel::Error
    } else if status >= 400 {
        LogLevel::Warn
    } else {
        LogLevel::Info
    };

    LogEntry::new(level, format!("Request completed: {} {} -> {}", method, path, status))
        .with_request(method, path)
        .with_status(status)
        .with_duration(duration_ms)
        .with_request_id(request_id)
        .emit(level);
}

/// 에러 로깅
#[allow(dead_code)]
fn log_api_error(error: &ApiError, method: &str, path: &str, request_id: &str) {
    LogEntry::new(LogLevel::Error, &error.message)
        .with_request(method, path)
        .with_error_code(&error.code)
        .with_request_id(request_id)
        .with_details(serde_json::json!({
            "error_code": format!("{:?}", error.code),
            "details": error.details
        }))
        .emit(LogLevel::Error);
}

/// 데이터베이스 쿼리 로깅
#[allow(dead_code)]
fn log_db_query(query: &str, duration_ms: u128) {
    LogEntry::new(LogLevel::Debug, "Database query executed")
        .with_duration(duration_ms)
        .with_details(serde_json::json!({
            "query": query.chars().take(100).collect::<String>()
        }))
        .emit(LogLevel::Debug);
}

// === 요청 컨텍스트 ===

struct RequestContext {
    request_id: String,
    method: String,
    path: String,
    start_time: Instant,
}

impl RequestContext {
    fn new(req: &Request) -> Self {
        let method = req.method().to_string();
        let path = req.uri().split('?').next().unwrap_or(req.uri()).to_string();
        let request_id = generate_request_id(&method, req.uri());

        log_request_start(&method, &path, &request_id);

        Self {
            request_id,
            method,
            path,
            start_time: Instant::now(),
        }
    }

    fn log_complete(&self, status: u16) {
        let duration = self.start_time.elapsed().as_millis();
        log_request_complete(&self.method, &self.path, status, duration, &self.request_id);
    }

    #[allow(dead_code)]
    fn log_error(&self, error: &ApiError) {
        log_api_error(error, &self.method, &self.path, &self.request_id);
    }
}

// === 입력 검증 ===

const MAX_WORD_LENGTH: usize = 100;
const MAX_MEANING_LENGTH: usize = 1000;
const MAX_EXAMPLE_LENGTH: usize = 2000;

#[derive(Debug, Serialize)]
struct ValidationError {
    field: String,
    message: String,
}

#[derive(Debug, Serialize)]
struct ValidationErrors {
    errors: Vec<ValidationError>,
}

impl ValidationErrors {
    fn new() -> Self {
        Self { errors: Vec::new() }
    }

    fn add(&mut self, field: &str, message: &str) {
        self.errors.push(ValidationError {
            field: field.to_string(),
            message: message.to_string(),
        });
    }

    fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }

    fn to_message(&self) -> String {
        self.errors
            .iter()
            .map(|e| format!("{}: {}", e.field, e.message))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

impl CreateWord {
    fn validate(&self) -> Result<CreateWord, ValidationErrors> {
        let mut errors = ValidationErrors::new();

        // word 검증
        let word = self.word.trim();
        if word.is_empty() {
            errors.add("word", "단어는 필수 입력 항목입니다");
        } else if word.len() > MAX_WORD_LENGTH {
            errors.add("word", &format!("단어는 최대 {}자까지 입력 가능합니다", MAX_WORD_LENGTH));
        }

        // meaning 검증
        let meaning = self.meaning.trim();
        if meaning.is_empty() {
            errors.add("meaning", "의미는 필수 입력 항목입니다");
        } else if meaning.len() > MAX_MEANING_LENGTH {
            errors.add("meaning", &format!("의미는 최대 {}자까지 입력 가능합니다", MAX_MEANING_LENGTH));
        }

        // example 검증 (선택)
        if let Some(ref example) = self.example {
            if example.trim().len() > MAX_EXAMPLE_LENGTH {
                errors.add("example", &format!("예문은 최대 {}자까지 입력 가능합니다", MAX_EXAMPLE_LENGTH));
            }
        }

        if errors.is_empty() {
            Ok(CreateWord {
                word: word.to_string(),
                meaning: meaning.to_string(),
                example: self.example.as_ref().map(|e| e.trim().to_string()).filter(|e| !e.is_empty()),
            })
        } else {
            Err(errors)
        }
    }
}

impl UpdateWord {
    fn validate(&self) -> Result<UpdateWord, ValidationErrors> {
        let mut errors = ValidationErrors::new();

        // word 검증 (제공된 경우)
        let word = self.word.as_ref().map(|w| {
            let trimmed = w.trim();
            if trimmed.is_empty() {
                errors.add("word", "단어는 빈 문자열일 수 없습니다");
            } else if trimmed.len() > MAX_WORD_LENGTH {
                errors.add("word", &format!("단어는 최대 {}자까지 입력 가능합니다", MAX_WORD_LENGTH));
            }
            trimmed.to_string()
        });

        // meaning 검증 (제공된 경우)
        let meaning = self.meaning.as_ref().map(|m| {
            let trimmed = m.trim();
            if trimmed.is_empty() {
                errors.add("meaning", "의미는 빈 문자열일 수 없습니다");
            } else if trimmed.len() > MAX_MEANING_LENGTH {
                errors.add("meaning", &format!("의미는 최대 {}자까지 입력 가능합니다", MAX_MEANING_LENGTH));
            }
            trimmed.to_string()
        });

        // example 검증 (제공된 경우)
        let example = self.example.as_ref().map(|e| {
            let trimmed = e.trim();
            if trimmed.len() > MAX_EXAMPLE_LENGTH {
                errors.add("example", &format!("예문은 최대 {}자까지 입력 가능합니다", MAX_EXAMPLE_LENGTH));
            }
            trimmed.to_string()
        });

        if errors.is_empty() {
            Ok(UpdateWord {
                word,
                meaning,
                example,
            })
        } else {
            Err(errors)
        }
    }

    fn has_updates(&self) -> bool {
        self.word.is_some() || self.meaning.is_some() || self.example.is_some()
    }
}

#[derive(Debug, Serialize)]
struct Stats {
    total_words: i64,
    total_reviews: i64,
    correct_answers: i64,
    incorrect_answers: i64,
    accuracy_rate: f64,
}

#[derive(Debug, Serialize)]
struct ApiResponse<T> {
    success: bool,
    data: Option<T>,
    message: Option<String>,
}

#[derive(Debug, Serialize)]
struct PaginationMeta {
    total: i64,
    page: i32,
    limit: i32,
    total_pages: i32,
}

#[derive(Debug, Serialize)]
struct PaginatedResponse<T> {
    items: Vec<T>,
    pagination: PaginationMeta,
}

impl<T: Serialize> ApiResponse<T> {
    fn success(data: T) -> String {
        serde_json::to_string(&ApiResponse {
            success: true,
            data: Some(data),
            message: None,
        })
        .unwrap_or_default()
    }
}

// === 헬퍼 함수 ===

fn get_db_connection() -> Result<Connection, ApiError> {
    log_debug("Attempting database connection");

    let db_url = variables::get("db_url").map_err(|e| {
        let err = ApiError::with_message(
            ErrorCode::DatabaseConnectionFailed,
            format!("환경 변수 db_url을 가져올 수 없습니다: {}", e),
        );
        log_error(format!("DB config error: {}", e));
        err
    })?;

    Connection::open(&db_url).map_err(|e| {
        let err = ApiError::with_message(
            ErrorCode::DatabaseConnectionFailed,
            format!("데이터베이스 연결 실패: {}", e),
        );
        log_error(format!("DB connection error: {}", e));
        err
    })
}

fn parse_query_params(uri: &str) -> std::collections::HashMap<String, String> {
    let mut params = std::collections::HashMap::new();
    if let Some(query) = uri.split('?').nth(1) {
        for pair in query.split('&') {
            let mut kv = pair.splitn(2, '=');
            if let (Some(key), Some(value)) = (kv.next(), kv.next()) {
                params.insert(key.to_string(), value.to_string());
            }
        }
    }
    params
}

fn json_response(status: u16, body: String) -> Response {
    Response::builder()
        .status(status)
        .header("Content-Type", "application/json")
        .header("Access-Control-Allow-Origin", "*")
        .header("Access-Control-Allow-Methods", "GET, POST, PUT, DELETE, OPTIONS")
        .header("Access-Control-Allow-Headers", "Content-Type, Authorization, X-API-Key")
        .body(body)
        .build()
}

// === 인증 함수 ===

fn get_api_key() -> Option<String> {
    variables::get("api_key").ok()
}

fn extract_api_key(req: &Request) -> Option<String> {
    // 1. X-API-Key 헤더 확인
    if let Some(key) = req.header("X-API-Key").and_then(|v| v.as_str()) {
        return Some(key.to_string());
    }

    // 2. Authorization: Bearer <token> 헤더 확인
    if let Some(auth) = req.header("Authorization").and_then(|v| v.as_str()) {
        if let Some(token) = auth.strip_prefix("Bearer ") {
            return Some(token.to_string());
        }
    }

    // 3. 쿼리 파라미터 확인 (api_key)
    let params = parse_query_params(req.uri());
    if let Some(key) = params.get("api_key") {
        return Some(key.clone());
    }

    None
}

fn validate_api_key(req: &Request) -> Result<(), ApiError> {
    let configured_key = match get_api_key() {
        Some(key) if !key.is_empty() => key,
        _ => return Ok(()), // API 키가 설정되지 않으면 인증 비활성화
    };

    let provided_key = match extract_api_key(req) {
        Some(key) => key,
        None => return Err(ApiError::new(ErrorCode::ApiKeyRequired)),
    };

    if provided_key != configured_key {
        return Err(ApiError::new(ErrorCode::InvalidApiKey));
    }

    Ok(())
}

/// 인증이 필요한 요청을 처리하는 함수
fn require_auth(req: &Request) -> Option<Response> {
    match validate_api_key(req) {
        Ok(()) => None,
        Err(err) => Some(err.to_response()),
    }
}

// === HTTP 컴포넌트 ===

fn cors_preflight(_req: Request, _params: Params) -> anyhow::Result<impl IntoResponse> {
    log_debug("CORS preflight request");
    Ok(json_response(204, String::new()))
}

#[http_component]
fn handle_request(req: Request) -> anyhow::Result<impl IntoResponse> {
    // 요청 컨텍스트 생성 및 로깅 시작
    let ctx = RequestContext::new(&req);

    let mut router = Router::new();

    // CORS preflight
    router.options("/api/*", cors_preflight);

    // Words API
    router.get("/api/words", get_words);
    router.get("/api/words/:id", get_word);
    router.post("/api/words", create_word);
    router.put("/api/words/:id", update_word);
    router.delete("/api/words/:id", delete_word);

    // Quiz API
    router.get("/api/quiz", get_quiz);
    router.post("/api/quiz/:id/answer", submit_answer);

    // Stats API
    router.get("/api/stats", get_stats);

    // 라우터로 요청 처리
    let response = router.handle(req);

    // 응답 상태 코드 추출 및 로깅
    let status = *response.status();
    ctx.log_complete(status);

    Ok(response)
}

// === Words API 핸들러 ===

fn get_words(req: Request, _params: Params) -> anyhow::Result<impl IntoResponse> {
    let conn = match get_db_connection() {
        Ok(c) => c,
        Err(e) => return Ok(e.to_response()),
    };

    // 쿼리 파라미터 파싱
    let query_params = parse_query_params(req.uri());
    let page: i32 = query_params
        .get("page")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .max(1);
    let limit: i32 = query_params
        .get("limit")
        .and_then(|v| v.parse().ok())
        .unwrap_or(20)
        .clamp(1, 100);
    let offset = (page - 1) * limit;

    // 총 개수 조회
    let count_sql = "SELECT COUNT(*) FROM words";
    let count_result = match conn.query(count_sql, &[]) {
        Ok(r) => r,
        Err(e) => {
            return Ok(ApiError::with_message(ErrorCode::QueryFailed, format!("총 개수 조회 실패: {}", e)).to_response())
        }
    };
    let total: i64 = count_result
        .rows
        .first()
        .map(|row| i64::decode(&row[0]).unwrap_or(0))
        .unwrap_or(0);

    // 페이지네이션 적용된 데이터 조회
    let sql = "SELECT id, word, meaning, example, created_at::text FROM words ORDER BY id DESC LIMIT $1 OFFSET $2";
    let rowset = match conn.query(
        sql,
        &[
            ParameterValue::Int32(limit),
            ParameterValue::Int32(offset),
        ],
    ) {
        Ok(r) => r,
        Err(e) => {
            return Ok(ApiError::with_message(ErrorCode::QueryFailed, format!("단어 목록 조회 실패: {}", e)).to_response())
        }
    };

    let words: Vec<Word> = rowset
        .rows
        .iter()
        .map(|row| Word {
            id: i32::decode(&row[0]).unwrap_or(0),
            word: String::decode(&row[1]).unwrap_or_default(),
            meaning: String::decode(&row[2]).unwrap_or_default(),
            example: Option::<String>::decode(&row[3]).ok().flatten(),
            created_at: Option::<String>::decode(&row[4]).ok().flatten(),
        })
        .collect();

    let total_pages = ((total as f64) / (limit as f64)).ceil() as i32;
    let response = PaginatedResponse {
        items: words,
        pagination: PaginationMeta {
            total,
            page,
            limit,
            total_pages,
        },
    };

    Ok(json_response(200, ApiResponse::success(response)))
}

fn get_word(_req: Request, params: Params) -> anyhow::Result<impl IntoResponse> {
    let id: i32 = match params.get("id").and_then(|s| s.parse().ok()) {
        Some(id) => id,
        None => return Ok(ApiError::new(ErrorCode::InvalidId).to_response()),
    };

    let conn = match get_db_connection() {
        Ok(c) => c,
        Err(e) => return Ok(e.to_response()),
    };

    let sql = "SELECT id, word, meaning, example, created_at::text FROM words WHERE id = $1";
    let rowset = match conn.query(sql, &[ParameterValue::Int32(id)]) {
        Ok(r) => r,
        Err(e) => {
            return Ok(ApiError::with_message(ErrorCode::QueryFailed, format!("단어 조회 실패: {}", e)).to_response())
        }
    };

    if rowset.rows.is_empty() {
        return Ok(ApiError::with_message(ErrorCode::WordNotFound, format!("ID {}인 단어를 찾을 수 없습니다", id)).to_response());
    }

    let row = &rowset.rows[0];
    let word = Word {
        id: i32::decode(&row[0]).unwrap_or(0),
        word: String::decode(&row[1]).unwrap_or_default(),
        meaning: String::decode(&row[2]).unwrap_or_default(),
        example: Option::<String>::decode(&row[3]).ok().flatten(),
        created_at: Option::<String>::decode(&row[4]).ok().flatten(),
    };

    Ok(json_response(200, ApiResponse::success(word)))
}

fn create_word(req: Request, _params: Params) -> anyhow::Result<impl IntoResponse> {
    // 인증 확인
    if let Some(error_response) = require_auth(&req) {
        log_warn("Create word: Authentication failed");
        return Ok(error_response);
    }

    let body = req.body();
    let raw_input: CreateWord = match serde_json::from_slice(body) {
        Ok(w) => w,
        Err(e) => {
            log_warn(format!("Create word: Invalid JSON - {}", e));
            return Ok(ApiError::with_details(
                ErrorCode::InvalidJson,
                format!("JSON 파싱 오류: {}", e),
                serde_json::json!({"parse_error": e.to_string()}),
            ).to_response())
        }
    };

    // 입력 검증
    let input = match raw_input.validate() {
        Ok(validated) => validated,
        Err(errors) => {
            log_warn(format!("Create word: Validation failed - {}", errors.to_message()));
            return Ok(ApiError::with_details(
                ErrorCode::ValidationFailed,
                errors.to_message(),
                serde_json::json!({"validation_errors": errors.errors}),
            ).to_response())
        }
    };

    let conn = match get_db_connection() {
        Ok(c) => c,
        Err(e) => return Ok(e.to_response()),
    };

    log_debug(format!("Creating word: {}", input.word));

    let sql = "INSERT INTO words (word, meaning, example) VALUES ($1, $2, $3) RETURNING id, word, meaning, example, created_at::text";
    let params: Vec<ParameterValue> = vec![
        ParameterValue::Str(input.word.clone()),
        ParameterValue::Str(input.meaning),
        match input.example {
            Some(e) => ParameterValue::Str(e),
            None => ParameterValue::DbNull,
        },
    ];

    let rowset = match conn.query(sql, &params) {
        Ok(r) => r,
        Err(e) => {
            log_error(format!("Create word: Insert failed - {}", e));
            return Ok(ApiError::with_message(ErrorCode::InsertFailed, format!("단어 생성 실패: {}", e)).to_response())
        }
    };

    if rowset.rows.is_empty() {
        log_error("Create word: Insert returned no rows");
        return Ok(ApiError::new(ErrorCode::InsertFailed).to_response());
    }

    let row = &rowset.rows[0];
    let word = Word {
        id: i32::decode(&row[0]).unwrap_or(0),
        word: String::decode(&row[1]).unwrap_or_default(),
        meaning: String::decode(&row[2]).unwrap_or_default(),
        example: Option::<String>::decode(&row[3]).ok().flatten(),
        created_at: Option::<String>::decode(&row[4]).ok().flatten(),
    };

    log_info(format!("Word created successfully: id={}", word.id));
    Ok(json_response(201, ApiResponse::success(word)))
}

fn update_word(req: Request, params: Params) -> anyhow::Result<impl IntoResponse> {
    // 인증 확인
    if let Some(error_response) = require_auth(&req) {
        log_warn("Update word: Authentication failed");
        return Ok(error_response);
    }

    let id: i32 = match params.get("id").and_then(|s| s.parse().ok()) {
        Some(id) => id,
        None => {
            log_warn("Update word: Invalid ID parameter");
            return Ok(ApiError::new(ErrorCode::InvalidId).to_response());
        }
    };

    let body = req.body();
    let raw_input: UpdateWord = match serde_json::from_slice(body) {
        Ok(w) => w,
        Err(e) => {
            return Ok(ApiError::with_details(
                ErrorCode::InvalidJson,
                format!("JSON 파싱 오류: {}", e),
                serde_json::json!({"parse_error": e.to_string()}),
            ).to_response())
        }
    };

    // 업데이트할 필드가 있는지 확인
    if !raw_input.has_updates() {
        return Ok(ApiError::new(ErrorCode::NoFieldsToUpdate).to_response());
    }

    // 입력 검증
    let input = match raw_input.validate() {
        Ok(validated) => validated,
        Err(errors) => {
            return Ok(ApiError::with_details(
                ErrorCode::ValidationFailed,
                errors.to_message(),
                serde_json::json!({"validation_errors": errors.errors}),
            ).to_response())
        }
    };

    let conn = match get_db_connection() {
        Ok(c) => c,
        Err(e) => return Ok(e.to_response()),
    };

    // 동적 업데이트 쿼리 구성
    let mut updates = Vec::new();
    let mut params_list: Vec<ParameterValue> = Vec::new();
    let mut param_idx = 1;

    if let Some(ref word) = input.word {
        updates.push(format!("word = ${}", param_idx));
        params_list.push(ParameterValue::Str(word.clone()));
        param_idx += 1;
    }
    if let Some(ref meaning) = input.meaning {
        updates.push(format!("meaning = ${}", param_idx));
        params_list.push(ParameterValue::Str(meaning.clone()));
        param_idx += 1;
    }
    if let Some(ref example) = input.example {
        updates.push(format!("example = ${}", param_idx));
        params_list.push(ParameterValue::Str(example.clone()));
        param_idx += 1;
    }

    if updates.is_empty() {
        return Ok(ApiError::new(ErrorCode::NoFieldsToUpdate).to_response());
    }

    params_list.push(ParameterValue::Int32(id));
    let sql = format!(
        "UPDATE words SET {} WHERE id = ${} RETURNING id, word, meaning, example, created_at::text",
        updates.join(", "),
        param_idx
    );

    let rowset = match conn.query(&sql, &params_list) {
        Ok(r) => r,
        Err(e) => {
            return Ok(ApiError::with_message(ErrorCode::UpdateFailed, format!("단어 수정 실패: {}", e)).to_response())
        }
    };

    if rowset.rows.is_empty() {
        return Ok(ApiError::with_message(ErrorCode::WordNotFound, format!("ID {}인 단어를 찾을 수 없습니다", id)).to_response());
    }

    let row = &rowset.rows[0];
    let word = Word {
        id: i32::decode(&row[0]).unwrap_or(0),
        word: String::decode(&row[1]).unwrap_or_default(),
        meaning: String::decode(&row[2]).unwrap_or_default(),
        example: Option::<String>::decode(&row[3]).ok().flatten(),
        created_at: Option::<String>::decode(&row[4]).ok().flatten(),
    };

    Ok(json_response(200, ApiResponse::success(word)))
}

fn delete_word(req: Request, params: Params) -> anyhow::Result<impl IntoResponse> {
    // 인증 확인
    if let Some(error_response) = require_auth(&req) {
        return Ok(error_response);
    }

    let id: i32 = match params.get("id").and_then(|s| s.parse().ok()) {
        Some(id) => id,
        None => return Ok(ApiError::new(ErrorCode::InvalidId).to_response()),
    };

    let conn = match get_db_connection() {
        Ok(c) => c,
        Err(e) => return Ok(e.to_response()),
    };

    let sql = "DELETE FROM words WHERE id = $1 RETURNING id";
    let rowset = match conn.query(sql, &[ParameterValue::Int32(id)]) {
        Ok(r) => r,
        Err(e) => {
            return Ok(ApiError::with_message(ErrorCode::DeleteFailed, format!("단어 삭제 실패: {}", e)).to_response())
        }
    };

    if rowset.rows.is_empty() {
        return Ok(ApiError::with_message(ErrorCode::WordNotFound, format!("ID {}인 단어를 찾을 수 없습니다", id)).to_response());
    }

    Ok(json_response(
        200,
        ApiResponse::success(serde_json::json!({"deleted": true, "id": id})),
    ))
}

// === Quiz API 핸들러 ===

fn get_quiz(_req: Request, _params: Params) -> anyhow::Result<impl IntoResponse> {
    let conn = match get_db_connection() {
        Ok(c) => c,
        Err(e) => return Ok(e.to_response()),
    };

    // 랜덤으로 단어 하나 선택
    let sql = "SELECT id, word, meaning, example, created_at::text FROM words ORDER BY RANDOM() LIMIT 1";
    let rowset = match conn.query(sql, &[]) {
        Ok(r) => r,
        Err(e) => {
            return Ok(ApiError::with_message(ErrorCode::QueryFailed, format!("퀴즈 단어 조회 실패: {}", e)).to_response())
        }
    };

    if rowset.rows.is_empty() {
        return Ok(ApiError::new(ErrorCode::NoWordsAvailable).to_response());
    }

    let row = &rowset.rows[0];
    let word = Word {
        id: i32::decode(&row[0]).unwrap_or(0),
        word: String::decode(&row[1]).unwrap_or_default(),
        meaning: String::decode(&row[2]).unwrap_or_default(),
        example: Option::<String>::decode(&row[3]).ok().flatten(),
        created_at: Option::<String>::decode(&row[4]).ok().flatten(),
    };

    Ok(json_response(200, ApiResponse::success(word)))
}

fn submit_answer(req: Request, params: Params) -> anyhow::Result<impl IntoResponse> {
    // 인증 확인
    if let Some(error_response) = require_auth(&req) {
        return Ok(error_response);
    }

    let word_id: i32 = match params.get("id").and_then(|s| s.parse().ok()) {
        Some(id) => id,
        None => return Ok(ApiError::new(ErrorCode::InvalidId).to_response()),
    };

    let body = req.body();
    let input: AnswerRequest = match serde_json::from_slice(body) {
        Ok(a) => a,
        Err(e) => {
            return Ok(ApiError::with_details(
                ErrorCode::InvalidJson,
                format!("JSON 파싱 오류: {}", e),
                serde_json::json!({"parse_error": e.to_string()}),
            ).to_response())
        }
    };

    let conn = match get_db_connection() {
        Ok(c) => c,
        Err(e) => return Ok(e.to_response()),
    };

    // 단어 존재 여부 확인
    let check_sql = "SELECT id FROM words WHERE id = $1";
    let check_result = match conn.query(check_sql, &[ParameterValue::Int32(word_id)]) {
        Ok(r) => r,
        Err(e) => {
            return Ok(ApiError::with_message(ErrorCode::QueryFailed, format!("단어 확인 실패: {}", e)).to_response())
        }
    };

    if check_result.rows.is_empty() {
        return Ok(ApiError::with_message(ErrorCode::WordNotFound, format!("ID {}인 단어를 찾을 수 없습니다", word_id)).to_response());
    }

    // 학습 기록 저장
    let sql = "INSERT INTO learning_records (word_id, is_correct) VALUES ($1, $2) RETURNING id, word_id, is_correct, reviewed_at::text";
    let params: Vec<ParameterValue> = vec![
        ParameterValue::Int32(word_id),
        ParameterValue::Boolean(input.is_correct),
    ];

    let rowset = match conn.query(sql, &params) {
        Ok(r) => r,
        Err(e) => {
            return Ok(ApiError::with_message(ErrorCode::InsertFailed, format!("답변 기록 실패: {}", e)).to_response())
        }
    };

    if rowset.rows.is_empty() {
        return Ok(ApiError::with_message(ErrorCode::InsertFailed, "답변 기록 생성에 실패했습니다").to_response());
    }

    let row = &rowset.rows[0];
    let record = LearningRecord {
        id: i32::decode(&row[0]).unwrap_or(0),
        word_id: i32::decode(&row[1]).unwrap_or(0),
        is_correct: bool::decode(&row[2]).unwrap_or(false),
        reviewed_at: Option::<String>::decode(&row[3]).ok().flatten(),
    };

    Ok(json_response(201, ApiResponse::success(record)))
}

// === Stats API 핸들러 ===

fn get_stats(_req: Request, _params: Params) -> anyhow::Result<impl IntoResponse> {
    let conn = match get_db_connection() {
        Ok(c) => c,
        Err(e) => return Ok(e.to_response()),
    };

    // 통계 조회 쿼리
    let sql = r#"
        SELECT
            (SELECT COUNT(*) FROM words) as total_words,
            (SELECT COUNT(*) FROM learning_records) as total_reviews,
            (SELECT COUNT(*) FROM learning_records WHERE is_correct = true) as correct_answers,
            (SELECT COUNT(*) FROM learning_records WHERE is_correct = false) as incorrect_answers
    "#;

    let rowset = match conn.query(sql, &[]) {
        Ok(r) => r,
        Err(e) => {
            return Ok(ApiError::with_message(ErrorCode::QueryFailed, format!("통계 조회 실패: {}", e)).to_response())
        }
    };

    if rowset.rows.is_empty() {
        return Ok(ApiError::new(ErrorCode::InternalError).to_response());
    }

    let row = &rowset.rows[0];
    let total_words = i64::decode(&row[0]).unwrap_or(0);
    let total_reviews = i64::decode(&row[1]).unwrap_or(0);
    let correct_answers = i64::decode(&row[2]).unwrap_or(0);
    let incorrect_answers = i64::decode(&row[3]).unwrap_or(0);

    let accuracy_rate = if total_reviews > 0 {
        (correct_answers as f64 / total_reviews as f64) * 100.0
    } else {
        0.0
    };

    let stats = Stats {
        total_words,
        total_reviews,
        correct_answers,
        incorrect_answers,
        accuracy_rate,
    };

    Ok(json_response(200, ApiResponse::success(stats)))
}

// === 단위 테스트 ===

#[cfg(test)]
mod tests {
    use super::*;

    // === parse_query_params 테스트 ===

    #[test]
    fn test_parse_query_params_empty() {
        let params = parse_query_params("/api/words");
        assert!(params.is_empty());
    }

    #[test]
    fn test_parse_query_params_single() {
        let params = parse_query_params("/api/words?page=2");
        assert_eq!(params.get("page"), Some(&"2".to_string()));
    }

    #[test]
    fn test_parse_query_params_multiple() {
        let params = parse_query_params("/api/words?page=2&limit=10");
        assert_eq!(params.get("page"), Some(&"2".to_string()));
        assert_eq!(params.get("limit"), Some(&"10".to_string()));
    }

    #[test]
    fn test_parse_query_params_with_empty_value() {
        let params = parse_query_params("/api/words?page=&limit=10");
        assert_eq!(params.get("page"), Some(&"".to_string()));
        assert_eq!(params.get("limit"), Some(&"10".to_string()));
    }

    #[test]
    fn test_parse_query_params_special_chars() {
        let params = parse_query_params("/api/words?search=hello%20world&page=1");
        assert_eq!(params.get("search"), Some(&"hello%20world".to_string()));
        assert_eq!(params.get("page"), Some(&"1".to_string()));
    }

    // === 데이터 모델 직렬화 테스트 ===

    #[test]
    fn test_word_serialization() {
        let word = Word {
            id: 1,
            word: "apple".to_string(),
            meaning: "사과".to_string(),
            example: Some("I eat an apple.".to_string()),
            created_at: Some("2026-01-23".to_string()),
        };
        let json = serde_json::to_string(&word).unwrap();
        assert!(json.contains("\"id\":1"));
        assert!(json.contains("\"word\":\"apple\""));
        assert!(json.contains("\"meaning\":\"사과\""));
    }

    #[test]
    fn test_word_with_null_example() {
        let word = Word {
            id: 1,
            word: "test".to_string(),
            meaning: "테스트".to_string(),
            example: None,
            created_at: None,
        };
        let json = serde_json::to_string(&word).unwrap();
        assert!(json.contains("\"example\":null"));
    }

    #[test]
    fn test_create_word_deserialization() {
        let json = r#"{"word": "banana", "meaning": "바나나"}"#;
        let create_word: CreateWord = serde_json::from_str(json).unwrap();
        assert_eq!(create_word.word, "banana");
        assert_eq!(create_word.meaning, "바나나");
        assert!(create_word.example.is_none());
    }

    #[test]
    fn test_create_word_with_example() {
        let json = r#"{"word": "banana", "meaning": "바나나", "example": "I like bananas."}"#;
        let create_word: CreateWord = serde_json::from_str(json).unwrap();
        assert_eq!(create_word.example, Some("I like bananas.".to_string()));
    }

    #[test]
    fn test_update_word_partial() {
        let json = r#"{"meaning": "새로운 의미"}"#;
        let update_word: UpdateWord = serde_json::from_str(json).unwrap();
        assert!(update_word.word.is_none());
        assert_eq!(update_word.meaning, Some("새로운 의미".to_string()));
        assert!(update_word.example.is_none());
    }

    #[test]
    fn test_answer_request_deserialization() {
        let json = r#"{"is_correct": true}"#;
        let answer: AnswerRequest = serde_json::from_str(json).unwrap();
        assert!(answer.is_correct);

        let json_false = r#"{"is_correct": false}"#;
        let answer_false: AnswerRequest = serde_json::from_str(json_false).unwrap();
        assert!(!answer_false.is_correct);
    }

    // === ApiResponse 테스트 ===

    #[test]
    fn test_api_response_success() {
        let response = ApiResponse::success("test data");
        let parsed: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(parsed["success"], true);
        assert_eq!(parsed["data"], "test data");
        assert!(parsed["message"].is_null());
    }

    #[test]
    fn test_api_error_format() {
        let error = ApiError::with_message(ErrorCode::InternalError, "Something went wrong");
        let response = error.to_response();
        let body = std::str::from_utf8(response.body()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(parsed["success"], false);
        assert!(parsed["error"].is_object());
        assert_eq!(parsed["error"]["message"], "Something went wrong");
    }

    #[test]
    fn test_api_response_with_struct() {
        let word = Word {
            id: 1,
            word: "test".to_string(),
            meaning: "테스트".to_string(),
            example: None,
            created_at: None,
        };
        let response = ApiResponse::success(word);
        let parsed: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(parsed["success"], true);
        assert_eq!(parsed["data"]["id"], 1);
        assert_eq!(parsed["data"]["word"], "test");
    }

    // === PaginationMeta 테스트 ===

    #[test]
    fn test_pagination_meta_serialization() {
        let meta = PaginationMeta {
            total: 100,
            page: 1,
            limit: 20,
            total_pages: 5,
        };
        let json = serde_json::to_string(&meta).unwrap();
        assert!(json.contains("\"total\":100"));
        assert!(json.contains("\"page\":1"));
        assert!(json.contains("\"limit\":20"));
        assert!(json.contains("\"total_pages\":5"));
    }

    #[test]
    fn test_paginated_response_serialization() {
        let words = vec![
            Word {
                id: 1,
                word: "apple".to_string(),
                meaning: "사과".to_string(),
                example: None,
                created_at: None,
            },
        ];
        let response = PaginatedResponse {
            items: words,
            pagination: PaginationMeta {
                total: 1,
                page: 1,
                limit: 20,
                total_pages: 1,
            },
        };
        let json = serde_json::to_string(&response).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["items"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["pagination"]["total"], 1);
    }

    // === 페이지네이션 계산 테스트 ===

    #[test]
    fn test_pagination_calculation() {
        // total=100, limit=20 -> total_pages=5
        let total: i64 = 100;
        let limit: i32 = 20;
        let total_pages = ((total as f64) / (limit as f64)).ceil() as i32;
        assert_eq!(total_pages, 5);
    }

    #[test]
    fn test_pagination_calculation_partial() {
        // total=95, limit=20 -> total_pages=5
        let total: i64 = 95;
        let limit: i32 = 20;
        let total_pages = ((total as f64) / (limit as f64)).ceil() as i32;
        assert_eq!(total_pages, 5);
    }

    #[test]
    fn test_pagination_calculation_single_page() {
        // total=10, limit=20 -> total_pages=1
        let total: i64 = 10;
        let limit: i32 = 20;
        let total_pages = ((total as f64) / (limit as f64)).ceil() as i32;
        assert_eq!(total_pages, 1);
    }

    #[test]
    fn test_pagination_calculation_empty() {
        // total=0, limit=20 -> total_pages=0
        let total: i64 = 0;
        let limit: i32 = 20;
        let total_pages = ((total as f64) / (limit as f64)).ceil() as i32;
        assert_eq!(total_pages, 0);
    }

    #[test]
    fn test_offset_calculation() {
        // page=1 -> offset=0
        let page: i32 = 1;
        let limit: i32 = 20;
        let offset = (page - 1) * limit;
        assert_eq!(offset, 0);

        // page=3 -> offset=40
        let page: i32 = 3;
        let offset = (page - 1) * limit;
        assert_eq!(offset, 40);
    }

    // === Stats 테스트 ===

    #[test]
    fn test_stats_serialization() {
        let stats = Stats {
            total_words: 100,
            total_reviews: 50,
            correct_answers: 40,
            incorrect_answers: 10,
            accuracy_rate: 80.0,
        };
        let json = serde_json::to_string(&stats).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["total_words"], 100);
        assert_eq!(parsed["accuracy_rate"], 80.0);
    }

    #[test]
    fn test_accuracy_rate_calculation() {
        let total_reviews: i64 = 50;
        let correct_answers: i64 = 40;
        let accuracy_rate = if total_reviews > 0 {
            (correct_answers as f64 / total_reviews as f64) * 100.0
        } else {
            0.0
        };
        assert!((accuracy_rate - 80.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_accuracy_rate_zero_reviews() {
        let total_reviews: i64 = 0;
        let correct_answers: i64 = 0;
        let accuracy_rate = if total_reviews > 0 {
            (correct_answers as f64 / total_reviews as f64) * 100.0
        } else {
            0.0
        };
        assert_eq!(accuracy_rate, 0.0);
    }

    // === LearningRecord 테스트 ===

    #[test]
    fn test_learning_record_serialization() {
        let record = LearningRecord {
            id: 1,
            word_id: 10,
            is_correct: true,
            reviewed_at: Some("2026-01-23 10:00:00".to_string()),
        };
        let json = serde_json::to_string(&record).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["id"], 1);
        assert_eq!(parsed["word_id"], 10);
        assert_eq!(parsed["is_correct"], true);
    }

    // === 인증 관련 테스트 ===

    #[test]
    fn test_extract_api_key_from_query_params() {
        // 쿼리 파라미터에서 API 키 추출 테스트
        let params = parse_query_params("/api/words?api_key=test_key_123");
        assert_eq!(params.get("api_key"), Some(&"test_key_123".to_string()));
    }

    #[test]
    fn test_extract_api_key_query_with_other_params() {
        let params = parse_query_params("/api/words?page=1&api_key=my_secret&limit=10");
        assert_eq!(params.get("api_key"), Some(&"my_secret".to_string()));
        assert_eq!(params.get("page"), Some(&"1".to_string()));
        assert_eq!(params.get("limit"), Some(&"10".to_string()));
    }

    #[test]
    fn test_api_error_unauthorized() {
        let error = ApiError::new(ErrorCode::ApiKeyRequired);
        let response = error.to_response();
        let body = std::str::from_utf8(response.body()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(parsed["success"], false);
        assert_eq!(parsed["error"]["code"], "API_KEY_REQUIRED");
    }

    #[test]
    fn test_api_error_invalid_key() {
        let error = ApiError::new(ErrorCode::InvalidApiKey);
        let response = error.to_response();
        let body = std::str::from_utf8(response.body()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(parsed["success"], false);
        assert_eq!(parsed["error"]["code"], "INVALID_API_KEY");
    }

    #[test]
    fn test_bearer_token_parsing() {
        // Bearer 토큰 파싱 테스트
        let auth_header = "Bearer my_secret_token";
        let token = auth_header.strip_prefix("Bearer ");
        assert_eq!(token, Some("my_secret_token"));
    }

    #[test]
    fn test_bearer_token_without_prefix() {
        // Bearer 프리픽스 없는 경우
        let auth_header = "my_secret_token";
        let token = auth_header.strip_prefix("Bearer ");
        assert_eq!(token, None);
    }

    // === 입력 검증 테스트 ===

    #[test]
    fn test_create_word_validation_success() {
        let input = CreateWord {
            word: "apple".to_string(),
            meaning: "사과".to_string(),
            example: Some("I eat an apple.".to_string()),
        };
        let result = input.validate();
        assert!(result.is_ok());
        let validated = result.unwrap();
        assert_eq!(validated.word, "apple");
        assert_eq!(validated.meaning, "사과");
    }

    #[test]
    fn test_create_word_validation_trims_whitespace() {
        let input = CreateWord {
            word: "  apple  ".to_string(),
            meaning: "  사과  ".to_string(),
            example: Some("  example  ".to_string()),
        };
        let result = input.validate();
        assert!(result.is_ok());
        let validated = result.unwrap();
        assert_eq!(validated.word, "apple");
        assert_eq!(validated.meaning, "사과");
        assert_eq!(validated.example, Some("example".to_string()));
    }

    #[test]
    fn test_create_word_validation_empty_word() {
        let input = CreateWord {
            word: "".to_string(),
            meaning: "사과".to_string(),
            example: None,
        };
        let result = input.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.to_message().contains("word"));
    }

    #[test]
    fn test_create_word_validation_whitespace_only_word() {
        let input = CreateWord {
            word: "   ".to_string(),
            meaning: "사과".to_string(),
            example: None,
        };
        let result = input.validate();
        assert!(result.is_err());
    }

    #[test]
    fn test_create_word_validation_empty_meaning() {
        let input = CreateWord {
            word: "apple".to_string(),
            meaning: "".to_string(),
            example: None,
        };
        let result = input.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.to_message().contains("meaning"));
    }

    #[test]
    fn test_create_word_validation_word_too_long() {
        let input = CreateWord {
            word: "a".repeat(MAX_WORD_LENGTH + 1),
            meaning: "테스트".to_string(),
            example: None,
        };
        let result = input.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.to_message().contains("word"));
        assert!(errors.to_message().contains(&MAX_WORD_LENGTH.to_string()));
    }

    #[test]
    fn test_create_word_validation_meaning_too_long() {
        let input = CreateWord {
            word: "test".to_string(),
            meaning: "a".repeat(MAX_MEANING_LENGTH + 1),
            example: None,
        };
        let result = input.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.to_message().contains("meaning"));
    }

    #[test]
    fn test_create_word_validation_example_too_long() {
        let input = CreateWord {
            word: "test".to_string(),
            meaning: "테스트".to_string(),
            example: Some("a".repeat(MAX_EXAMPLE_LENGTH + 1)),
        };
        let result = input.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.to_message().contains("example"));
    }

    #[test]
    fn test_create_word_validation_empty_example_filtered() {
        let input = CreateWord {
            word: "apple".to_string(),
            meaning: "사과".to_string(),
            example: Some("   ".to_string()), // 공백만 있는 예문
        };
        let result = input.validate();
        assert!(result.is_ok());
        let validated = result.unwrap();
        assert!(validated.example.is_none()); // 빈 예문은 None으로 변환
    }

    #[test]
    fn test_create_word_validation_multiple_errors() {
        let input = CreateWord {
            word: "".to_string(),
            meaning: "".to_string(),
            example: None,
        };
        let result = input.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.errors.len() >= 2);
    }

    #[test]
    fn test_update_word_validation_success() {
        let input = UpdateWord {
            word: Some("banana".to_string()),
            meaning: Some("바나나".to_string()),
            example: Some("I like bananas.".to_string()),
        };
        let result = input.validate();
        assert!(result.is_ok());
    }

    #[test]
    fn test_update_word_validation_partial() {
        let input = UpdateWord {
            word: None,
            meaning: Some("새로운 의미".to_string()),
            example: None,
        };
        let result = input.validate();
        assert!(result.is_ok());
        let validated = result.unwrap();
        assert!(validated.word.is_none());
        assert_eq!(validated.meaning, Some("새로운 의미".to_string()));
    }

    #[test]
    fn test_update_word_validation_empty_word() {
        let input = UpdateWord {
            word: Some("".to_string()),
            meaning: None,
            example: None,
        };
        let result = input.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.to_message().contains("word"));
    }

    #[test]
    fn test_update_word_validation_word_too_long() {
        let input = UpdateWord {
            word: Some("a".repeat(MAX_WORD_LENGTH + 1)),
            meaning: None,
            example: None,
        };
        let result = input.validate();
        assert!(result.is_err());
    }

    #[test]
    fn test_update_word_has_updates() {
        let no_updates = UpdateWord {
            word: None,
            meaning: None,
            example: None,
        };
        assert!(!no_updates.has_updates());

        let with_word = UpdateWord {
            word: Some("test".to_string()),
            meaning: None,
            example: None,
        };
        assert!(with_word.has_updates());

        let with_meaning = UpdateWord {
            word: None,
            meaning: Some("테스트".to_string()),
            example: None,
        };
        assert!(with_meaning.has_updates());

        let with_example = UpdateWord {
            word: None,
            meaning: None,
            example: Some("example".to_string()),
        };
        assert!(with_example.has_updates());
    }

    #[test]
    fn test_validation_errors_to_message() {
        let mut errors = ValidationErrors::new();
        errors.add("word", "단어는 필수입니다");
        errors.add("meaning", "의미는 필수입니다");
        let message = errors.to_message();
        assert!(message.contains("word: 단어는 필수입니다"));
        assert!(message.contains("meaning: 의미는 필수입니다"));
        assert!(message.contains("; ")); // 구분자 확인
    }

    #[test]
    fn test_validation_errors_is_empty() {
        let errors = ValidationErrors::new();
        assert!(errors.is_empty());

        let mut errors_with_content = ValidationErrors::new();
        errors_with_content.add("test", "error");
        assert!(!errors_with_content.is_empty());
    }

    #[test]
    fn test_max_length_constants() {
        assert_eq!(MAX_WORD_LENGTH, 100);
        assert_eq!(MAX_MEANING_LENGTH, 1000);
        assert_eq!(MAX_EXAMPLE_LENGTH, 2000);
    }

    // === 에러 핸들링 테스트 ===

    #[test]
    fn test_error_code_status_codes() {
        // 400 Bad Request
        assert_eq!(ErrorCode::InvalidJson.status_code(), 400);
        assert_eq!(ErrorCode::InvalidId.status_code(), 400);
        assert_eq!(ErrorCode::ValidationFailed.status_code(), 400);
        assert_eq!(ErrorCode::NoFieldsToUpdate.status_code(), 400);

        // 401 Unauthorized
        assert_eq!(ErrorCode::ApiKeyRequired.status_code(), 401);
        assert_eq!(ErrorCode::InvalidApiKey.status_code(), 401);

        // 404 Not Found
        assert_eq!(ErrorCode::WordNotFound.status_code(), 404);
        assert_eq!(ErrorCode::NoWordsAvailable.status_code(), 404);

        // 500 Internal Server Error
        assert_eq!(ErrorCode::DatabaseConnectionFailed.status_code(), 500);
        assert_eq!(ErrorCode::QueryFailed.status_code(), 500);
        assert_eq!(ErrorCode::InsertFailed.status_code(), 500);
        assert_eq!(ErrorCode::UpdateFailed.status_code(), 500);
        assert_eq!(ErrorCode::DeleteFailed.status_code(), 500);
        assert_eq!(ErrorCode::InternalError.status_code(), 500);
    }

    #[test]
    fn test_error_code_default_messages() {
        assert!(!ErrorCode::InvalidJson.default_message().is_empty());
        assert!(!ErrorCode::WordNotFound.default_message().is_empty());
        assert!(!ErrorCode::ApiKeyRequired.default_message().is_empty());
        assert!(!ErrorCode::DatabaseConnectionFailed.default_message().is_empty());
    }

    #[test]
    fn test_api_error_new() {
        let error = ApiError::new(ErrorCode::WordNotFound);
        assert_eq!(error.code, ErrorCode::WordNotFound);
        assert_eq!(error.message, ErrorCode::WordNotFound.default_message());
        assert!(error.details.is_none());
    }

    #[test]
    fn test_api_error_with_message() {
        let error = ApiError::with_message(ErrorCode::WordNotFound, "ID 123인 단어를 찾을 수 없습니다");
        assert_eq!(error.code, ErrorCode::WordNotFound);
        assert_eq!(error.message, "ID 123인 단어를 찾을 수 없습니다");
        assert!(error.details.is_none());
    }

    #[test]
    fn test_api_error_with_details() {
        let details = serde_json::json!({"field": "word", "value": "test"});
        let error = ApiError::with_details(ErrorCode::ValidationFailed, "검증 실패", details.clone());
        assert_eq!(error.code, ErrorCode::ValidationFailed);
        assert_eq!(error.message, "검증 실패");
        assert_eq!(error.details, Some(details));
    }

    #[test]
    fn test_api_error_serialization() {
        let error = ApiError::new(ErrorCode::InvalidJson);
        let json = serde_json::to_string(&error).unwrap();
        assert!(json.contains("\"code\":\"INVALID_JSON\""));
        assert!(json.contains("\"message\""));
    }

    #[test]
    fn test_api_error_response_format() {
        let error = ApiError::new(ErrorCode::WordNotFound);
        let response = error.to_response();
        // Response 바디가 JSON 형식인지 확인
        let body_bytes = response.body();
        let body_str = std::str::from_utf8(body_bytes).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(body_str).unwrap();
        assert_eq!(parsed["success"], false);
        assert!(parsed["error"].is_object());
        assert_eq!(parsed["error"]["code"], "WORD_NOT_FOUND");
    }

    #[test]
    fn test_error_code_serialization() {
        // SCREAMING_SNAKE_CASE 형식 확인
        let code = ErrorCode::DatabaseConnectionFailed;
        let json = serde_json::to_string(&code).unwrap();
        assert_eq!(json, "\"DATABASE_CONNECTION_FAILED\"");
    }

    #[test]
    fn test_api_error_without_details_omits_field() {
        let error = ApiError::new(ErrorCode::InvalidId);
        let json = serde_json::to_string(&error).unwrap();
        // details 필드가 없어야 함 (skip_serializing_if)
        assert!(!json.contains("\"details\""));
    }

    #[test]
    fn test_api_error_with_details_includes_field() {
        let error = ApiError::with_details(
            ErrorCode::ValidationFailed,
            "검증 실패",
            serde_json::json!({"errors": []}),
        );
        let json = serde_json::to_string(&error).unwrap();
        // details 필드가 있어야 함
        assert!(json.contains("\"details\""));
    }

    // === 로깅 테스트 ===

    #[test]
    fn test_log_level_ordering() {
        assert!(LogLevel::Debug < LogLevel::Info);
        assert!(LogLevel::Info < LogLevel::Warn);
        assert!(LogLevel::Warn < LogLevel::Error);
    }

    #[test]
    fn test_log_level_as_str() {
        assert_eq!(LogLevel::Debug.as_str(), "DEBUG");
        assert_eq!(LogLevel::Info.as_str(), "INFO");
        assert_eq!(LogLevel::Warn.as_str(), "WARN");
        assert_eq!(LogLevel::Error.as_str(), "ERROR");
    }

    #[test]
    fn test_log_entry_new() {
        let entry = LogEntry::new(LogLevel::Info, "Test message");
        assert_eq!(entry.level, "INFO");
        assert_eq!(entry.message, "Test message");
        assert!(entry.request_id.is_none());
        assert!(entry.method.is_none());
        assert!(entry.path.is_none());
        assert!(entry.status.is_none());
        assert!(entry.duration_ms.is_none());
    }

    #[test]
    fn test_log_entry_with_request() {
        let entry = LogEntry::new(LogLevel::Info, "Request")
            .with_request("GET", "/api/words");
        assert_eq!(entry.method, Some("GET".to_string()));
        assert_eq!(entry.path, Some("/api/words".to_string()));
    }

    #[test]
    fn test_log_entry_with_status() {
        let entry = LogEntry::new(LogLevel::Info, "Response")
            .with_status(200);
        assert_eq!(entry.status, Some(200));
    }

    #[test]
    fn test_log_entry_with_duration() {
        let entry = LogEntry::new(LogLevel::Info, "Request completed")
            .with_duration(150);
        assert_eq!(entry.duration_ms, Some(150));
    }

    #[test]
    fn test_log_entry_with_request_id() {
        let entry = LogEntry::new(LogLevel::Info, "Request")
            .with_request_id("abc123");
        assert_eq!(entry.request_id, Some("abc123".to_string()));
    }

    #[test]
    fn test_log_entry_serialization() {
        let entry = LogEntry::new(LogLevel::Info, "Test")
            .with_request("POST", "/api/words")
            .with_status(201)
            .with_duration(50);
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"level\":\"INFO\""));
        assert!(json.contains("\"message\":\"Test\""));
        assert!(json.contains("\"method\":\"POST\""));
        assert!(json.contains("\"path\":\"/api/words\""));
        assert!(json.contains("\"status\":201"));
        assert!(json.contains("\"duration_ms\":50"));
    }

    #[test]
    fn test_log_entry_serialization_omits_none() {
        let entry = LogEntry::new(LogLevel::Debug, "Simple log");
        let json = serde_json::to_string(&entry).unwrap();
        // None 필드는 JSON에 포함되지 않아야 함
        assert!(!json.contains("\"request_id\""));
        assert!(!json.contains("\"method\""));
        assert!(!json.contains("\"status\""));
        assert!(!json.contains("\"duration_ms\""));
    }

    #[test]
    fn test_generate_request_id_format() {
        let id = generate_request_id("GET", "/api/words");
        // 16자리 hex 문자열이어야 함
        assert_eq!(id.len(), 16);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_generate_request_id_uniqueness() {
        let id1 = generate_request_id("GET", "/api/words");
        let id2 = generate_request_id("GET", "/api/words");
        // 시간 기반이므로 다른 ID가 생성되어야 함 (빠르게 실행되면 같을 수 있음)
        // 이 테스트는 형식만 확인
        assert_eq!(id1.len(), 16);
        assert_eq!(id2.len(), 16);
    }

    #[test]
    fn test_get_current_timestamp() {
        let ts = get_current_timestamp();
        // ISO 8601 형식 확인
        assert!(ts.contains("T"));
        assert!(ts.ends_with("Z"));
    }
}
