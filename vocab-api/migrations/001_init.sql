-- 영어 단어 암기 서비스 데이터베이스 스키마

-- 단어 테이블
CREATE TABLE IF NOT EXISTS words (
    id SERIAL PRIMARY KEY,
    word VARCHAR(100) NOT NULL,
    meaning TEXT NOT NULL,
    example TEXT,
    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

-- 학습 기록 테이블
CREATE TABLE IF NOT EXISTS learning_records (
    id SERIAL PRIMARY KEY,
    word_id INTEGER NOT NULL REFERENCES words(id) ON DELETE CASCADE,
    is_correct BOOLEAN NOT NULL,
    reviewed_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

-- 인덱스 생성
CREATE INDEX IF NOT EXISTS idx_words_word ON words(word);
CREATE INDEX IF NOT EXISTS idx_learning_records_word_id ON learning_records(word_id);
CREATE INDEX IF NOT EXISTS idx_learning_records_reviewed_at ON learning_records(reviewed_at);
