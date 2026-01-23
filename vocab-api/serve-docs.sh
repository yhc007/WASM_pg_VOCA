#!/bin/bash

# API 문서 서버 실행 스크립트
# Swagger UI를 로컬에서 확인할 수 있습니다.

PORT="${1:-8080}"

echo "========================================"
echo "  Vocab API Documentation Server"
echo "========================================"
echo ""
echo "  URL: http://localhost:$PORT/docs/"
echo ""
echo "  종료하려면 Ctrl+C를 누르세요."
echo "========================================"
echo ""

cd "$(dirname "$0")"

# Python 3 사용 가능 여부 확인
if command -v python3 &> /dev/null; then
    python3 -m http.server "$PORT"
elif command -v python &> /dev/null; then
    python -m http.server "$PORT"
else
    echo "Error: Python이 설치되어 있지 않습니다."
    echo "다음 명령어로 설치하세요: brew install python"
    exit 1
fi
