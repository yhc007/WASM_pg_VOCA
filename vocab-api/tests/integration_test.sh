#!/bin/bash

# Vocab API 통합 테스트 스크립트
# 사용법: ./tests/integration_test.sh [BASE_URL] [API_KEY]
# 예시: ./tests/integration_test.sh http://localhost:3000
# 예시: ./tests/integration_test.sh http://localhost:3000 my_secret_key

set -e

BASE_URL="${1:-http://localhost:3000}"
API_KEY="${2:-}"
PASSED=0
FAILED=0
CREATED_WORD_ID=""

# 색상 정의
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

# 테스트 헬퍼 함수
test_endpoint() {
    local name="$1"
    local method="$2"
    local endpoint="$3"
    local data="$4"
    local expected_status="$5"
    local check_field="$6"
    local check_value="$7"
    local use_auth="${8:-true}"  # 기본적으로 인증 사용

    echo -n "테스트: $name... "

    # 인증 헤더 구성
    local auth_header=""
    if [ -n "$API_KEY" ] && [ "$use_auth" = "true" ]; then
        auth_header="-H \"X-API-Key: $API_KEY\""
    fi

    if [ -n "$data" ]; then
        if [ -n "$API_KEY" ] && [ "$use_auth" = "true" ]; then
            response=$(curl -s -w "\n%{http_code}" -X "$method" \
                -H "Content-Type: application/json" \
                -H "X-API-Key: $API_KEY" \
                -d "$data" \
                "${BASE_URL}${endpoint}")
        else
            response=$(curl -s -w "\n%{http_code}" -X "$method" \
                -H "Content-Type: application/json" \
                -d "$data" \
                "${BASE_URL}${endpoint}")
        fi
    else
        if [ -n "$API_KEY" ] && [ "$use_auth" = "true" ]; then
            response=$(curl -s -w "\n%{http_code}" -X "$method" \
                -H "X-API-Key: $API_KEY" \
                "${BASE_URL}${endpoint}")
        else
            response=$(curl -s -w "\n%{http_code}" -X "$method" \
                "${BASE_URL}${endpoint}")
        fi
    fi

    status=$(echo "$response" | tail -n 1)
    body=$(echo "$response" | sed '$d')

    if [ "$status" != "$expected_status" ]; then
        echo -e "${RED}실패${NC} (상태: $status, 예상: $expected_status)"
        echo "응답: $body"
        ((FAILED++))
        return 1
    fi

    if [ -n "$check_field" ] && [ -n "$check_value" ]; then
        actual=$(echo "$body" | python3 -c "import sys,json; print(json.load(sys.stdin)$check_field)" 2>/dev/null || echo "")
        if [ "$actual" != "$check_value" ]; then
            echo -e "${RED}실패${NC} (필드 검증 실패: $check_field = $actual, 예상: $check_value)"
            ((FAILED++))
            return 1
        fi
    fi

    echo -e "${GREEN}성공${NC}"
    ((PASSED++))

    # 생성된 단어 ID 저장 (필요한 경우)
    if [ "$name" = "단어 생성" ]; then
        CREATED_WORD_ID=$(echo "$body" | python3 -c "import sys,json; print(json.load(sys.stdin)['data']['id'])" 2>/dev/null || echo "")
    fi

    return 0
}

echo ""
echo "========================================"
echo "  Vocab API 통합 테스트"
echo "  서버: $BASE_URL"
if [ -n "$API_KEY" ]; then
    echo "  인증: API Key 사용"
else
    echo "  인증: 비활성화"
fi
echo "========================================"
echo ""

# === 단어 API 테스트 ===
echo -e "${YELLOW}[단어 API 테스트]${NC}"

# 1. 단어 목록 조회
test_endpoint "단어 목록 조회" "GET" "/api/words" "" "200" "['success']" "True"

# 2. 단어 목록 조회 (페이지네이션)
test_endpoint "페이지네이션 (page=1, limit=5)" "GET" "/api/words?page=1&limit=5" "" "200" "['data']['pagination']['limit']" "5"

# 3. 단어 생성
test_endpoint "단어 생성" "POST" "/api/words" '{"word":"integration_test","meaning":"통합 테스트","example":"This is an integration test."}' "201" "['success']" "True"

# 4. 생성된 단어 조회
if [ -n "$CREATED_WORD_ID" ]; then
    test_endpoint "단어 조회 (ID: $CREATED_WORD_ID)" "GET" "/api/words/$CREATED_WORD_ID" "" "200" "['data']['word']" "integration_test"
fi

# 5. 단어 수정
if [ -n "$CREATED_WORD_ID" ]; then
    test_endpoint "단어 수정" "PUT" "/api/words/$CREATED_WORD_ID" '{"meaning":"수정된 통합 테스트"}' "200" "['data']['meaning']" "수정된 통합 테스트"
fi

# 6. 존재하지 않는 단어 조회
test_endpoint "존재하지 않는 단어 조회" "GET" "/api/words/999999" "" "404" "['success']" "False"

echo ""

# === 퀴즈 API 테스트 ===
echo -e "${YELLOW}[퀴즈 API 테스트]${NC}"

# 7. 퀴즈 단어 가져오기
test_endpoint "퀴즈 단어 가져오기" "GET" "/api/quiz" "" "200" "['success']" "True"

# 8. 퀴즈 답변 제출 (정답)
if [ -n "$CREATED_WORD_ID" ]; then
    test_endpoint "퀴즈 답변 (정답)" "POST" "/api/quiz/$CREATED_WORD_ID/answer" '{"is_correct":true}' "201" "['data']['is_correct']" "True"
fi

# 9. 퀴즈 답변 제출 (오답)
if [ -n "$CREATED_WORD_ID" ]; then
    test_endpoint "퀴즈 답변 (오답)" "POST" "/api/quiz/$CREATED_WORD_ID/answer" '{"is_correct":false}' "201" "['data']['is_correct']" "False"
fi

echo ""

# === 통계 API 테스트 ===
echo -e "${YELLOW}[통계 API 테스트]${NC}"

# 10. 통계 조회
test_endpoint "통계 조회" "GET" "/api/stats" "" "200" "['success']" "True"

echo ""

# === 정리 (생성된 테스트 데이터 삭제) ===
echo -e "${YELLOW}[정리]${NC}"

if [ -n "$CREATED_WORD_ID" ]; then
    test_endpoint "테스트 데이터 삭제" "DELETE" "/api/words/$CREATED_WORD_ID" "" "200" "['data']['deleted']" "True"
fi

echo ""

# === CORS 테스트 ===
echo -e "${YELLOW}[CORS 테스트]${NC}"

echo -n "테스트: OPTIONS preflight... "
cors_response=$(curl -s -w "\n%{http_code}" -X OPTIONS \
    -H "Origin: http://example.com" \
    -H "Access-Control-Request-Method: POST" \
    "${BASE_URL}/api/words")
cors_status=$(echo "$cors_response" | tail -n 1)

if [ "$cors_status" = "204" ]; then
    echo -e "${GREEN}성공${NC}"
    ((PASSED++))
else
    echo -e "${RED}실패${NC} (상태: $cors_status)"
    ((FAILED++))
fi

echo ""

# === 에러 케이스 테스트 ===
echo -e "${YELLOW}[에러 케이스 테스트]${NC}"

# 잘못된 JSON
test_endpoint "잘못된 JSON 요청" "POST" "/api/words" 'invalid json' "400" "['success']" "False"

# 필수 필드 누락
test_endpoint "필수 필드 누락" "POST" "/api/words" '{"word":"test"}' "400" "" ""

# 빈 업데이트
test_endpoint "빈 업데이트 요청" "PUT" "/api/words/1" '{}' "400" "['success']" "False"

echo ""

# === 인증 테스트 (API_KEY가 설정된 경우에만) ===
if [ -n "$API_KEY" ]; then
    echo -e "${YELLOW}[인증 테스트]${NC}"

    # 인증 없이 보호된 엔드포인트 접근
    echo -n "테스트: 인증 없이 단어 생성 시도... "
    unauth_response=$(curl -s -w "\n%{http_code}" -X POST \
        -H "Content-Type: application/json" \
        -d '{"word":"test","meaning":"테스트"}' \
        "${BASE_URL}/api/words")
    unauth_status=$(echo "$unauth_response" | tail -n 1)
    if [ "$unauth_status" = "401" ]; then
        echo -e "${GREEN}성공${NC} (401 Unauthorized)"
        ((PASSED++))
    else
        echo -e "${RED}실패${NC} (상태: $unauth_status, 예상: 401)"
        ((FAILED++))
    fi

    # 잘못된 API 키로 접근
    echo -n "테스트: 잘못된 API 키로 단어 생성 시도... "
    invalid_response=$(curl -s -w "\n%{http_code}" -X POST \
        -H "Content-Type: application/json" \
        -H "X-API-Key: wrong_key_123" \
        -d '{"word":"test","meaning":"테스트"}' \
        "${BASE_URL}/api/words")
    invalid_status=$(echo "$invalid_response" | tail -n 1)
    if [ "$invalid_status" = "401" ]; then
        echo -e "${GREEN}성공${NC} (401 Unauthorized)"
        ((PASSED++))
    else
        echo -e "${RED}실패${NC} (상태: $invalid_status, 예상: 401)"
        ((FAILED++))
    fi

    # Bearer 토큰으로 인증
    echo -n "테스트: Bearer 토큰으로 인증... "
    bearer_response=$(curl -s -w "\n%{http_code}" -X GET \
        -H "Authorization: Bearer $API_KEY" \
        "${BASE_URL}/api/words")
    bearer_status=$(echo "$bearer_response" | tail -n 1)
    if [ "$bearer_status" = "200" ]; then
        echo -e "${GREEN}성공${NC}"
        ((PASSED++))
    else
        echo -e "${RED}실패${NC} (상태: $bearer_status)"
        ((FAILED++))
    fi

    # 쿼리 파라미터로 인증
    echo -n "테스트: 쿼리 파라미터로 인증... "
    query_response=$(curl -s -w "\n%{http_code}" -X GET \
        "${BASE_URL}/api/words?api_key=$API_KEY")
    query_status=$(echo "$query_response" | tail -n 1)
    if [ "$query_status" = "200" ]; then
        echo -e "${GREEN}성공${NC}"
        ((PASSED++))
    else
        echo -e "${RED}실패${NC} (상태: $query_status)"
        ((FAILED++))
    fi
fi

echo ""
echo "========================================"
echo "  테스트 결과"
echo "========================================"
echo -e "  ${GREEN}성공: $PASSED${NC}"
echo -e "  ${RED}실패: $FAILED${NC}"
echo "========================================"
echo ""

if [ $FAILED -gt 0 ]; then
    exit 1
fi

exit 0
