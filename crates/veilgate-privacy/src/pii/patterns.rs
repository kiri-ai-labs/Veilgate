pub const EMAIL_PATTERN: &str = r#"(?<![A-Za-z0-9_.+-])[A-Za-z0-9_+-]+(?:\.[A-Za-z0-9_+-]+)*@(?:[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?\.)+[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?(?![A-Za-z0-9_-])"#;
pub const TAIWAN_MOBILE_PATTERN: &str =
    r#"(?<![A-Za-z0-9_])(?:09\d{2}|(?:\+?886[- ]?)9\d{2})[- ]?\d{3}[- ]?\d{3}(?![A-Za-z0-9_])"#;
pub const TAIWAN_LANDLINE_PATTERN: &str = r#"(?<![A-Za-z0-9_+])(?:\(0[2-8]\d{0,2}\)|0[2-8]\d{0,2}|\+?886[- ]?\(?[2-8]\d{0,2}\)?)[- ]?\d{2,4}[- ]?\d{4}(?![A-Za-z0-9_])"#;
pub const TAIWAN_ADDRESS_PATTERN: &str = r#"(?:(?:[台臺]北|新北|桃園|[台臺]中|[台臺]南|高雄|基隆|新竹|嘉義|苗栗|彰化|南投|雲林|屏東|宜蘭|花蓮|[台臺]東|澎湖|金門|連江)[縣市])?(?:(?:(?![在到於住家是從往去來和跟與及我你他她])[\x{4e00}-\x{9fff}]){1,3}[區鄉鎮市])?(?:(?:(?![在到於住家是從往去來和跟與及我你他她])[\x{4e00}-\x{9fff}]){1,3}[村里](?:\d+鄰)?)?(?:(?:(?![在到於住家是從往去來和跟與及我你他她])[\x{4e00}-\x{9fff}])|\d){1,8}?(?:路|街|大道)(?:\s*[東西南北]?[一二三四五六七八九十\d]+段)?(?:\s*\d+\s*巷)?(?:\s*\d+\s*弄)?\s*\d+(?:[-之]\d+)?\s*號(?:\s*之\s*\d+)?(?:\s*\d+\s*[樓F](?:\s*之\s*\d+)?)?"#;
pub const STREET_ADDRESS_PATTERN: &str = r#"(?<![A-Za-z0-9_])\d{1,6}\s+(?:[A-Z][A-Za-z.'-]*\s+){1,4}(?:Street|St|Avenue|Ave|Road|Rd|Boulevard|Blvd|Lane|Ln|Drive|Dr|Way|Court|Ct|Place|Pl|Terrace|Parkway|Pkwy)\b\.?(?:,?\s*(?:Apt|Suite|Unit|#)\.?\s*[A-Za-z0-9-]+)?"#;
pub const TAIWAN_ID_PATTERN: &str = r#"(?i)(?<![A-Za-z0-9_])[A-Z][12]\d{8}(?![A-Za-z0-9_])"#;
pub const TAIWAN_ARC_PATTERN: &str = r#"(?i)(?<![A-Za-z0-9_])[A-Z][89]\d{8}(?![A-Za-z0-9_])"#;
pub const TAIWAN_OLD_ARC_PATTERN: &str = r#"(?i)(?:居留證|居留|統一證號|\bARC\b|\bUI No\b|resident (?:permit|certificate))[^\n]{0,24}?(?<![A-Za-z0-9])(?P<value>[A-Z][A-D]\d{8})(?![A-Za-z0-9_])"#;
pub const CREDIT_CARD_PATTERN: &str = r#"(?<!\d)(?:\d[ -]?){12,18}\d(?!\d)"#;
pub const TAIWAN_UBN_PATTERN: &str =
    r#"(?i)(?:統一編號|統編|UBN|VAT(?: number)?|tax id)\s*[:：#]?\s*(?P<value>\d{8})(?!\d)"#;
pub const PASSPORT_PATTERN: &str = r#"(?i)(?:護照(?:號碼|號)?|passport(?: (?:no\.?|number))?)\s*[:：#]?\s*(?P<value>[A-Z0-9]{6,9})(?![A-Za-z0-9_])"#;
pub const NHI_CARD_PATTERN: &str = r#"(?i)(?:健保卡(?:號|號碼)?|NHI(?: card)?(?: number)?)\s*[:：#]?\s*(?P<value>\d{4}[- ]?\d{4}[- ]?\d{4})(?!\d)"#;
pub const API_KEY_PATTERN: &str = r#"(?<![A-Za-z0-9_])(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}|AKIA[0-9A-Z]{16}|ASIA[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,}|AIza[0-9A-Za-z_-]{35}|xox[abprs]-[A-Za-z0-9-]{10,})"#;
pub const JWT_PATTERN: &str =
    r#"(?<![A-Za-z0-9_])eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"#;
pub const PRIVATE_KEY_PATTERN: &str =
    r#"-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----[\s\S]*?-----END (?:[A-Z]+ )*PRIVATE KEY-----"#;
pub const PASSWORD_PATTERN: &str =
    r#"(?i)(?:password|passwd|pwd|passcode|密碼)\s*[:=：]\s*(?P<value>[^\s,;，；]{4,})"#;
pub const CARD_PREFIXES: &str = r#"(?:222[1-9]|22[3-9]\d|2[3-6]\d{2}|27[01]\d|2720|[3-6]\d{3})\d+"#;
pub const NOT_AFTER_WORD: &str = r#"(?<![A-Za-z0-9_])"#;
pub const NOT_BEFORE_WORD: &str = r#"(?![A-Za-z0-9_])"#;
