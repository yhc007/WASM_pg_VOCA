# PostgreSQL + WebAssembly 기반 어휘 학습 서비스

## 프로젝트 개요

이 프로젝트는 **Rust + WebAssembly + PostgreSQL**을 사용하여 구축된 풀스택 어휘 학습 애플리케이션입니다. 백엔드는 Fermyon Spin 프레임워크를 사용하여 WASM으로 컴파일되며, 프론트엔드는 Astro 프레임워크로 구현된 Harry Potter 테마 UI입니다.

```
┌─────────────────────────────────────────────────────────────────────┐
│                        Architecture Overview                         │
├─────────────────────────────────────────────────────────────────────┤
│                                                                      │
│   ┌──────────────┐     HTTP      ┌──────────────┐                   │
│   │   Frontend   │ ──────────▶   │   Spin App   │                   │
│   │   (Astro)    │ ◀──────────   │   (WASM)     │                   │
│   │  Port: 4321  │    JSON       │  Port: 3000  │                   │
│   └──────────────┘               └──────┬───────┘                   │
│                                         │                            │
│                                         │ spin_sdk::pg              │
│                                         │ (Host Function Calls)     │
│                                         ▼                            │
│                                  ┌──────────────┐                   │
│                                  │  PostgreSQL  │                   │
│                                  │  Port: 5432  │                   │
│                                  └──────────────┘                   │
│                                                                      │
└─────────────────────────────────────────────────────────────────────┘
```

---

## 1. 기술 스택

| 레이어 | 기술 | 버전 | 설명 |
|--------|------|------|------|
| **Frontend** | Astro | 5.x | 정적 사이트 생성 + 클라이언트 JS |
| **Backend** | Rust + Spin | 3.0 | WebAssembly 마이크로서비스 |
| **Runtime** | WASM (wasm32-wasip1) | - | WebAssembly System Interface |
| **Database** | PostgreSQL | 14+ | 관계형 데이터베이스 |

---

## 2. WebAssembly + PostgreSQL 기술 상세

### 2.1 WASM에서 PostgreSQL 연결의 과제

일반적인 환경에서는 애플리케이션이 직접 TCP 소켓을 열어 PostgreSQL에 연결합니다. 하지만 WebAssembly는 **샌드박스 환경**에서 실행되므로 다음과 같은 제약이 있습니다:

1. **네트워크 접근 불가**: WASM 모듈은 직접적인 소켓/네트워크 API에 접근할 수 없음
2. **시스템 콜 제한**: 파일 시스템, 환경 변수 등 시스템 리소스 접근 제한
3. **메모리 격리**: 선형 메모리 내에서만 동작

### 2.2 Spin의 Host Function 기반 해결 방식

Spin 프레임워크는 **Host Functions**를 통해 이 문제를 해결합니다:

```
┌─────────────────────────────────────────────────────────────────────┐
│                    WASM ↔ PostgreSQL 통신 구조                        │
├─────────────────────────────────────────────────────────────────────┤
│                                                                      │
│   ┌─────────────────────────────────────────┐                       │
│   │         WASM Module (Guest)             │                       │
│   │  ┌───────────────────────────────────┐  │                       │
│   │  │     Rust Application Code         │  │                       │
│   │  │  ┌─────────────────────────────┐  │  │                       │
│   │  │  │  spin_sdk::pg::Connection   │  │  │                       │
│   │  │  │  - open()                   │  │  │                       │
│   │  │  │  - query()                  │  │  │                       │
│   │  │  │  - execute()                │  │  │                       │
│   │  │  └──────────────┬──────────────┘  │  │                       │
│   │  └─────────────────┼─────────────────┘  │                       │
│   └────────────────────┼────────────────────┘                       │
│                        │                                             │
│                        │ Host Function Call                         │
│                        │ (WASI + Spin ABI)                          │
│                        ▼                                             │
│   ┌─────────────────────────────────────────┐                       │
│   │         Spin Runtime (Host)             │                       │
│   │  ┌───────────────────────────────────┐  │                       │
│   │  │   PostgreSQL Client Library       │  │                       │
│   │  │   (Native TCP Connection)         │  │                       │
│   │  └──────────────┬────────────────────┘  │                       │
│   └─────────────────┼───────────────────────┘                       │
│                     │                                                │
│                     │ TCP/IP                                        │
│                     ▼                                                │
│   ┌─────────────────────────────────────────┐                       │
│   │           PostgreSQL Server             │                       │
│   └─────────────────────────────────────────┘                       │
│                                                                      │
└─────────────────────────────────────────────────────────────────────┘
```

### 2.3 Host Function 동작 원리

**1. Import 선언 (Guest → Host)**
```rust
// spin_sdk 내부에서 정의됨
#[link(wasm_import_module = "spin:postgres/postgres@3.0.0")]
extern "C" {
    fn open(address: *const u8, address_len: usize) -> i32;
    fn query(conn: i32, statement: *const u8, ...) -> i32;
}
```

**2. Host 측 구현 (Spin Runtime)**
```
Spin Runtime이 WASM 모듈을 로드할 때:
1. import된 함수들을 Host 구현체에 연결
2. WASM이 해당 함수를 호출하면 Host 코드가 실행됨
3. Host는 실제 PostgreSQL 클라이언트로 네이티브 연결 수행
```

**3. 데이터 전달 방식**
```
┌─────────────────────────────────────────────────────────────────────┐
│                     데이터 직렬화 흐름                                │
├─────────────────────────────────────────────────────────────────────┤
│                                                                      │
│   WASM (Guest)                    Host (Spin Runtime)               │
│   ────────────                    ───────────────────               │
│                                                                      │
│   1. Rust 구조체를 선형 메모리에 직렬화                                │
│      ParameterValue::Str("hello")                                   │
│              │                                                       │
│              ▼                                                       │
│      [메모리 주소: 0x1000]                                            │
│      [바이트: 05 68 65 6c 6c 6f]  (길이 + UTF-8)                     │
│              │                                                       │
│              │ Host Function Call                                   │
│              │ (포인터 + 길이 전달)                                   │
│              ▼                                                       │
│   2. Host가 WASM 메모리에서 데이터 읽기                                │
│      - 선형 메모리 접근 (안전한 읽기)                                  │
│      - 네이티브 타입으로 역직렬화                                      │
│              │                                                       │
│              ▼                                                       │
│   3. PostgreSQL 쿼리 실행                                            │
│      - 네이티브 PostgreSQL 프로토콜 사용                               │
│      - 결과 수신                                                     │
│              │                                                       │
│              ▼                                                       │
│   4. 결과를 WASM 메모리에 기록                                        │
│      - Host가 결과 데이터를 직렬화                                    │
│      - WASM 선형 메모리에 기록                                        │
│              │                                                       │
│              ▼                                                       │
│   5. WASM이 결과 역직렬화                                             │
│      RowSet { rows: [...] }                                         │
│                                                                      │
└─────────────────────────────────────────────────────────────────────┘
```

### 2.4 실제 코드에서의 사용

```rust
// 1. Spin SDK의 PostgreSQL 모듈 임포트
use spin_sdk::pg::{Connection, Decode, ParameterValue};

// 2. 데이터베이스 연결 (Host Function 호출)
fn get_db_connection() -> Result<Connection, ApiError> {
    // 환경 변수에서 DB URL 가져오기 (Host Function)
    let db_url = variables::get("db_url")?;

    // 연결 열기 (Host Function → 실제 TCP 연결은 Host가 수행)
    Connection::open(&db_url)
}

// 3. 쿼리 실행
fn get_words(conn: &Connection) -> Vec<Word> {
    // SQL 쿼리 실행 (Host Function)
    // - WASM: SQL 문자열을 메모리에 기록
    // - Host: 메모리에서 읽어 PostgreSQL에 전송
    // - Host: 결과를 WASM 메모리에 기록
    // - WASM: 결과 역직렬화
    let rowset = conn.query(
        "SELECT id, word, meaning FROM words WHERE id = $1",
        &[ParameterValue::Int32(1)]
    )?;

    // 4. 결과 디코딩
    rowset.rows.iter().map(|row| Word {
        id: i32::decode(&row[0]).unwrap_or(0),
        word: String::decode(&row[1]).unwrap_or_default(),
        meaning: String::decode(&row[2]).unwrap_or_default(),
    }).collect()
}
```

### 2.5 Spin 설정 (spin.toml)

```toml
spin_manifest_version = 2

[application]
name = "vocab-api"
version = "0.1.0"

# 환경 변수 정의
[variables]
db_url = { default = "postgres://user@localhost/vocab_db" }

# HTTP 트리거 설정
[[trigger.http]]
route = "/api/..."
component = "vocab-api"

# 컴포넌트 설정
[component.vocab-api]
source = "target/wasm32-wasip1/release/vocab_api.wasm"

# 핵심: 허용된 외부 호스트 목록
# WASM은 샌드박스이므로 명시적으로 허용해야 함
allowed_outbound_hosts = ["postgres://localhost:5432"]

# 빌드 명령
[component.vocab-api.build]
command = "cargo build --target wasm32-wasip1 --release"

# 변수 바인딩
[component.vocab-api.variables]
db_url = "{{ db_url }}"
```

### 2.6 보안 모델

```
┌─────────────────────────────────────────────────────────────────────┐
│                        Spin 보안 모델                                │
├─────────────────────────────────────────────────────────────────────┤
│                                                                      │
│   ┌─────────────────────────────────────────────────────────────┐   │
│   │                     Capability-Based Security                │   │
│   ├─────────────────────────────────────────────────────────────┤   │
│   │                                                              │   │
│   │   WASM 컴포넌트는 명시적으로 허용된 리소스만 접근 가능         │   │
│   │                                                              │   │
│   │   [spin.toml]                                                │   │
│   │   allowed_outbound_hosts = ["postgres://localhost:5432"]     │   │
│   │                                                              │   │
│   │   ✓ postgres://localhost:5432  → 허용됨                      │   │
│   │   ✗ postgres://other-host:5432 → 차단됨                      │   │
│   │   ✗ redis://localhost:6379     → 차단됨 (목록에 없음)         │   │
│   │   ✗ http://api.external.com    → 차단됨                      │   │
│   │                                                              │   │
│   └─────────────────────────────────────────────────────────────┘   │
│                                                                      │
│   장점:                                                              │
│   - 최소 권한 원칙 (Principle of Least Privilege)                   │
│   - 공급망 공격 방지 (악성 의존성이 네트워크 접근 불가)               │
│   - 런타임에 정책 적용 (WASM 코드 수정 없이 제한 가능)               │
│                                                                      │
└─────────────────────────────────────────────────────────────────────┘
```

### 2.7 성능 특성

| 항목 | 설명 |
|------|------|
| **Cold Start** | ~10-50ms (WASM 인스턴스 생성 + 초기화) |
| **Warm Start** | ~1-5ms (기존 인스턴스 재사용 시) |
| **DB 연결** | 요청마다 새 연결 (연결 풀링은 Host 레벨에서 처리) |
| **메모리** | 컴포넌트당 격리된 선형 메모리 (기본 64MB) |
| **바이너리 크기** | ~500KB - 2MB (의존성에 따라 다름) |

---

## 3. 데이터베이스 스키마

```sql
-- 단어 테이블
CREATE TABLE words (
    id SERIAL PRIMARY KEY,
    word VARCHAR(100) NOT NULL,
    meaning TEXT NOT NULL,
    example TEXT,
    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

-- 학습 기록 테이블
CREATE TABLE learning_records (
    id SERIAL PRIMARY KEY,
    word_id INTEGER REFERENCES words(id) ON DELETE CASCADE,
    is_correct BOOLEAN NOT NULL,
    reviewed_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

-- 인덱스
CREATE INDEX idx_words_word ON words(word);
CREATE INDEX idx_learning_records_word_id ON learning_records(word_id);
CREATE INDEX idx_learning_records_reviewed_at ON learning_records(reviewed_at);
```

---

## 4. API 명세

### 4.1 Words API

| Method | Endpoint | 설명 | 인증 |
|--------|----------|------|------|
| GET | `/api/words` | 단어 목록 (페이지네이션) | 불필요 |
| GET | `/api/words/:id` | 단어 상세 | 불필요 |
| POST | `/api/words` | 단어 생성 | 필요 |
| PUT | `/api/words/:id` | 단어 수정 | 필요 |
| DELETE | `/api/words/:id` | 단어 삭제 | 필요 |

### 4.2 Quiz API

| Method | Endpoint | 설명 | 인증 |
|--------|----------|------|------|
| GET | `/api/quiz` | 랜덤 퀴즈 단어 | 불필요 |
| POST | `/api/quiz/:id/answer` | 답변 제출 | 필요 |

### 4.3 Stats API

| Method | Endpoint | 설명 | 인증 |
|--------|----------|------|------|
| GET | `/api/stats` | 학습 통계 | 불필요 |

### 4.4 인증 방법

```bash
# 방법 1: X-API-Key 헤더
curl -H "X-API-Key: your_key" -X POST /api/words

# 방법 2: Bearer Token
curl -H "Authorization: Bearer your_key" -X POST /api/words

# 방법 3: Query Parameter
curl -X POST "/api/words?api_key=your_key"
```

### 4.5 에러 응답 형식

```json
{
  "success": false,
  "error": {
    "code": "WORD_NOT_FOUND",
    "message": "ID 123인 단어를 찾을 수 없습니다",
    "details": null
  }
}
```

**에러 코드 목록:**

| 코드 | HTTP 상태 | 설명 |
|------|-----------|------|
| `INVALID_JSON` | 400 | JSON 파싱 오류 |
| `INVALID_ID` | 400 | 유효하지 않은 ID |
| `VALIDATION_FAILED` | 400 | 입력값 검증 실패 |
| `NO_FIELDS_TO_UPDATE` | 400 | 업데이트할 필드 없음 |
| `API_KEY_REQUIRED` | 401 | API 키 필요 |
| `INVALID_API_KEY` | 401 | 유효하지 않은 API 키 |
| `WORD_NOT_FOUND` | 404 | 단어 없음 |
| `NO_WORDS_AVAILABLE` | 404 | 퀴즈용 단어 없음 |
| `DATABASE_CONNECTION_FAILED` | 500 | DB 연결 실패 |
| `QUERY_FAILED` | 500 | 쿼리 실패 |

---

## 5. 프론트엔드 구조

```
vocab-frontend/
├── src/
│   ├── layouts/
│   │   └── MainLayout.astro      # 공통 레이아웃 (네비게이션, 푸터)
│   ├── components/
│   │   ├── WordCard.astro        # 단어 카드 컴포넌트
│   │   └── Pagination.astro      # 페이지네이션 컴포넌트
│   ├── pages/
│   │   ├── index.astro           # 단어 목록 (Spellbook)
│   │   ├── quiz.astro            # 퀴즈 모드 (O.W.L. Exam)
│   │   └── stats.astro           # 통계 대시보드 (Progress)
│   └── styles/
│       └── global.css            # 전역 스타일 (Harry Potter 테마)
└── public/
    └── favicon.svg               # Hogwarts 방패 아이콘
```

### 5.1 디자인 테마

- **색상 팔레트**: Hogwarts 4개 기숙사 색상
  - Gryffindor: `#740001`, `#D3A625`
  - Slytherin: `#1A472A`, `#AAAAAA`
  - Ravenclaw: `#0E1A40`, `#ECBC5A`
  - Hufflepuff: `#ECBC5A`, `#372E29`

- **타이포그래피**:
  - Display: Cinzel Decorative (고딕/마법사 느낌)
  - Heading: Cinzel
  - Body: Cormorant Garamond

- **애니메이션**:
  - `spell-reveal`: 요소 등장 애니메이션
  - `spell-glow`: 마법 빛나는 효과
  - `floatDust`: 떠다니는 마법 먼지

---

## 6. 실행 방법

### 6.1 사전 요구사항

```bash
# Rust 및 WASM 타겟 설치
rustup target add wasm32-wasip1

# Spin CLI 설치
curl -fsSL https://developer.fermyon.com/downloads/install.sh | bash
sudo mv spin /usr/local/bin/

# Node.js (Frontend용)
brew install node  # macOS
```

### 6.2 데이터베이스 설정

```bash
# PostgreSQL 접속
psql -U postgres

# 데이터베이스 생성
CREATE DATABASE vocab_db;
\c vocab_db

# 테이블 생성
CREATE TABLE words (
    id SERIAL PRIMARY KEY,
    word VARCHAR(100) NOT NULL,
    meaning TEXT NOT NULL,
    example TEXT,
    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE learning_records (
    id SERIAL PRIMARY KEY,
    word_id INTEGER REFERENCES words(id) ON DELETE CASCADE,
    is_correct BOOLEAN NOT NULL,
    reviewed_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
```

### 6.3 백엔드 실행

```bash
cd vocab-api

# 환경 변수 설정 (.env)
cat > .env << EOF
SPIN_VARIABLE_DB_URL=postgres://username@localhost/vocab_db
SPIN_VARIABLE_API_KEY=
SPIN_VARIABLE_LOG_LEVEL=info
EOF

# 빌드 및 실행
spin build
spin up
# → http://localhost:3000
```

### 6.4 프론트엔드 실행

```bash
cd vocab-frontend

# 의존성 설치
npm install

# 개발 서버 실행
npm run dev
# → http://localhost:4321

# 프로덕션 빌드
npm run build
```

---

## 7. 테스트

```bash
cd vocab-api

# 단위 테스트 실행
cargo test

# 테스트 결과 예시
running 71 tests
test tests::test_parse_query_params_empty ... ok
test tests::test_word_serialization ... ok
test tests::test_error_code_status_codes ... ok
...
test result: ok. 71 passed; 0 failed
```

### 7.1 API 테스트 (curl)

```bash
# 단어 목록 조회
curl http://localhost:3000/api/words

# 단어 생성
curl -X POST http://localhost:3000/api/words \
  -H "Content-Type: application/json" \
  -d '{"word":"hello","meaning":"안녕"}'

# 퀴즈 단어 가져오기
curl http://localhost:3000/api/quiz

# 통계 조회
curl http://localhost:3000/api/stats
```

---

## 8. 프로젝트 구조 전체

```
/Volumes/T7/Work/WASM/Pgsql/
├── vocab-api/                    # Rust + Spin 백엔드
│   ├── src/
│   │   └── lib.rs               # 메인 애플리케이션 (2000+ lines)
│   ├── Cargo.toml               # Rust 의존성
│   ├── spin.toml                # Spin 설정
│   ├── .env                     # 환경 변수
│   └── openapi.yaml             # API 문서 (OpenAPI 3.0)
│
├── vocab-frontend/               # Astro 프론트엔드
│   ├── src/
│   │   ├── layouts/
│   │   ├── components/
│   │   ├── pages/
│   │   └── styles/
│   ├── public/
│   ├── package.json
│   └── astro.config.mjs
│
└── DOCUMENTATION.md             # 이 문서
```

---

## 9. 참고 자료

- [Fermyon Spin Documentation](https://developer.fermyon.com/spin/v3/)
- [Spin PostgreSQL SDK](https://developer.fermyon.com/spin/v3/pg)
- [WebAssembly System Interface (WASI)](https://wasi.dev/)
- [Astro Documentation](https://docs.astro.build/)

---

## 10. 라이선스

MIT License
