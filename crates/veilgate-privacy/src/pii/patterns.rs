pub const EMAIL_PATTERN: &str = r#"(?<![A-Za-z0-9_.+-])[A-Za-z0-9_+-]+(?:\.[A-Za-z0-9_+-]+)*@(?:[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?\.)+[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?(?![A-Za-z0-9_-])"#;
pub const TAIWAN_MOBILE_PATTERN: &str = r#"(?<![A-Za-z0-9_\p{Nd}])(?:[0０][9９]\d{2}|(?:\+?[8８][8８][6６][- ]?)[9９]\d{2})[- ]?\d{3}[- ]?\d{3}(?![A-Za-z0-9_\p{Nd}])"#;
pub const TAIWAN_LANDLINE_PATTERN: &str = r#"(?<![A-Za-z0-9_+\p{Nd}])(?:\(0[2-8]\d{0,2}\)|0[2-8]\d{0,2}|\+?886[- ]?\(?[2-8]\d{0,2}\)?)[- ]?\d{2,4}[- ]?\d{4}(?![A-Za-z0-9_\p{Nd}])"#;
macro_rules! taiwan_county_city {
    () => {
        r#"(?:(?:[台臺]北|新北|桃園|[台臺]中|[台臺]南|高雄|基隆|新竹|嘉義|苗栗|彰化|南投|雲林|屏東|宜蘭|花蓮|[台臺]東|澎湖|金門|連江)[縣市])"#
    };
}
pub const TAIWAN_ADDRESS_PATTERN: &str = concat!(
    r#"(?:(?="#,
    taiwan_county_city!(),
    r#")|(?!(?:(?![路街號])[\x{4e00}-\x{9fff}]){0,8}[至為为]"#,
    taiwan_county_city!(),
    r#"))"#,
    taiwan_county_city!(),
    r#"?(?:(?:(?![在到於住家是從往去來和跟與及我你他她址])[\x{4e00}-\x{9fff}]){1,3}[區鄉鎮市])?(?:(?:(?![在到於住家是從往去來和跟與及我你他她址])[\x{4e00}-\x{9fff}]){1,3}[村里](?:\d+鄰)?)?(?:(?:(?![在到於住家是從往去來和跟與及我你他她址])[\x{4e00}-\x{9fff}])|\d){1,8}?(?:路|街|大道)(?:\s*[東西南北]?[一二三四五六七八九十\d]+段)?(?:\s*\d+\s*巷)?(?:\s*\d+\s*弄)?\s*\d+(?:[-之]\d+)?\s*號(?:\s*之\s*\d+)?(?:\s*\d+\s*[樓F](?:\s*之\s*\d+)?)?"#
);
pub const STREET_ADDRESS_PATTERN: &str = r#"(?<![A-Za-z0-9_])\d{1,6}\s+(?:[A-Z][A-Za-z.'-]*\s+){1,4}(?:Street|St|Avenue|Ave|Road|Rd|Boulevard|Blvd|Lane|Ln|Drive|Dr|Way|Court|Ct|Place|Pl|Terrace|Parkway|Pkwy)\b\.?(?:,?\s*(?:Apt|Suite|Unit|#)\.?\s*[A-Za-z0-9-]+)?"#;
pub const TAIWAN_ID_PATTERN: &str = r#"(?i)(?<![A-Za-z0-9_])[A-Z][12１２]\d{8}(?![A-Za-z0-9_])"#;
pub const TAIWAN_ARC_PATTERN: &str =
    r#"(?i)(?<![A-Za-z0-9_])[A-Z][89８９]\d{8}(?![A-Za-z0-9_]|\d)"#;
pub const TAIWAN_OLD_ARC_PATTERN: &str = r#"(?i)(?:(?:居留證|居留|統一證號|\bARC\b|\bUI No\b|\bresiden(?:t|ce)[ \t]+(?:permit|certificate)(?:[ \t]+(?:no\.?|number)(?:[ \t]+recorded[ \t]+for[ \t]+the[ \t]+(?:holder|contractor|employee|applicant)[ \t]+(?:is|was))?)?)[^\n]{0,24}?|\b(?:arc|resident_certificate)_(?:no|number)\b[ \t]*(?:[|][ \t]*value[ \t]*)?[:=][ \t]*)(?<![A-Za-z0-9])(?P<value>[A-Z][A-D]\d{8})(?![A-Za-z0-9_]|\d)"#;
pub const CREDIT_CARD_PATTERN: &str = r#"(?<!\d)(?:\d[ -]?){12,18}\d(?!\d)"#;

// Accept field wrappers and explicit assignment words without searching arbitrary nearby text.
macro_rules! identifier_value_separator {
    () => {
        r#"[ \t]*[)）]?[ \t]*(?:(?:欄位[ \t]*)?(?:已登錄|登錄為|已填入|填入|填寫|輸入|記為|為|是|field[ \t]+(?:changed[ \t]+to|is)|(?:on[ \t]+file[ \t]+)?(?:is|was)\b)|(?:欄位[ \t]*)?(?:[0-9]{1,2}[ \t]*碼[ \t]*)?格式(?:驗證|測試)[，,：:][ \t]*輸入)?[ \t]*[:：#=]?[ \t]*"#
    };
}

pub const TAIWAN_UBN_PATTERN: &str = concat!(
    r#"(?i)(?:統一編號|統編|\b(?:UBN\b|(?:seller|buyer|vendor|company)_ubn\b|unified[ \t]+business[ \t]+(?:no\b\.?|number\b))|\bVAT(?: number)?\b|\btax id\b)"#,
    identifier_value_separator!(),
    r#"(?P<value>\d{8})(?!\d)"#
);
pub const PASSPORT_PATTERN: &str = concat!(
    r#"(?i)(?:(?:護照(?:號碼|號)?|\bpassport(?:[ \t]+(?:no\.?|number))?)"#,
    identifier_value_separator!(),
    r#"|\bpassport_(?:no|number)\b[ \t]*(?:[|][ \t]*(?:value[ \t]*[:=][ \t]*)?|[:=][ \t]*)"#,
    // ICAO Doc 9303 uses P as the document-code prefix. Also require issuer context.
    r#"|\bdocument[ \t]+(?:type|code)[ \t]*[:=][ \t]*P[PEDORTSLMU]?[ \t]*[,;|][ \t]*document[ \t]+(?:no\b\.?|number\b)[ \t]*[:=][ \t]*(?=[A-Z0-9]{6,9}[ \t]*[,;|][ \t]*issuing[ \t]+(?:country|state)[ \t]*[:=][ \t]*[A-Z]{3}\b)"#,
    r#")(?P<value>(?=[A-Z0-9]{0,8}[0-9])[A-Z0-9]{6,9})(?![A-Za-z0-9_])"#,
);
pub const NHI_CARD_PATTERN: &str = concat!(
    r#"(?i)(?:(?:健保[ \t]*(?:IC[ \t]*)?卡(?:卡?號碼|卡?號)?(?:資料[ \t]*匯入(?:批次)?[ \t]*(?:[/|]|\r?\n)[ \t]*卡號)?|\bNHI(?:[ \t]+card)?(?:[ \t]+(?:no\.?|number))?|\bnational[ \t]+health[ \t]+insurance[ \t]+card[ \t]+(?:no\b\.?|number\b))"#,
    identifier_value_separator!(),
    r#"|\bnhi_card_(?:no|number)\b[ \t]*(?:[|][ \t]*value[ \t]*)?[:=][ \t]*|\b(?:ins|insurance)_type[ \t]*=[ \t]*NHI[ \t]*[|][ \t]*card_(?:no|number)[ \t]*=[ \t]*)(?P<value>\d{4}[- ]?\d{4}[- ]?\d{4})(?!\d)"#
);
pub const API_KEY_PATTERN: &str = r#"(?<![A-Za-z0-9_])(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}|AKIA[0-9A-Z]{16}|ASIA[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,}|AIza[0-9A-Za-z_-]{35}|xox[abprs]-[A-Za-z0-9-]{10,})"#;
pub const JWT_PATTERN: &str =
    r#"(?<![A-Za-z0-9_])eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"#;
pub const PRIVATE_KEY_PATTERN: &str =
    r#"-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----[\s\S]*?-----END (?:[A-Z]+ )*PRIVATE KEY-----"#;
pub const PASSWORD_PATTERN: &str = concat!(
    r#"(?i)(?:(?:\b(?:password|passwd|pwd|passcode)\b|密碼)(?:[ \t]*(?:欄位[ \t]*[（(](?:合成資料|假資料|測試資料)[）)][ \t]*|[|][ \t]*value[ \t]*)?[:=：][ \t]*"#,
    r#"|[ \t]*(?:欄位(?:[ \t]*(?:填入|示意))?|範例|為|是|provided[ \t]+to[ \t]+the[ \t]+user[ \t]+(?:is|was))?[ \t]+(?=[^\s,;，；]{0,63}[A-Z])(?=[^\s,;，；]{0,63}[0-9])(?=[^\s,;，；]{0,63}[!@#$%&?]))"#,
    r#"|\b(?:db|database|login|reset)_(?:password|passwd|pwd)\b[ \t]*[:=][ \t]*"#,
    r#")(?P<value>(?:(?![（(](?:教學用|假資料|合成資料|非真實|僅供|測試用))[^\s,;，；]){4,})"#,
);
pub const CARD_PREFIXES: &str = r#"(?:222[1-9]|22[3-9]\d|2[3-6]\d{2}|27[01]\d|2720|[3-6]\d{3})\d+"#;
pub const NOT_AFTER_WORD: &str = r#"(?<![A-Za-z0-9_])"#;
pub const NOT_BEFORE_WORD: &str = r#"(?![A-Za-z0-9_])"#;
pub const CHINESE_SURNAME: &str = "(?:歐陽|司馬|諸葛|上官|司徒|張簡|范姜|陳|林|黃|張|李|王|吳|劉|蔡|楊|許|鄭|謝|郭|洪|曾|邱|廖|賴|周|徐|蘇|葉|莊|呂|江|何|蕭|羅|潘|簡|朱|鍾|游|彭|詹|胡|施|沈|余|盧|梁|趙|顏|柯|翁|魏|孫|戴|范|宋|鄧|杜|傅|侯|曹|薛|丁|卓|阮|馬|董|溫|唐|藍|蔣|紀|姚|馮|歐|湯|康|姜|汪|鄒|尤|巫|鐘|黎|涂|龔|嚴|韓|袁|童|陸|夏|柳|邵|錢|伍|倪|譚|駱|熊|秦|顧|俞|雷|饒|闕|凌|崔|辛|辜|陶|葛|池|孟|褚|殷|麥|賀|賈|莫|裴|樊|佘|陈|黄|张|刘|杨|许|郑|谢|赖|苏|叶|庄|吕|萧|罗|钟|卢|赵|颜|孙|邓|汤|邹|龚|严|韩|陆|钱|谭|骆|顾|饶|阙)";
pub const CHINESE_GIVEN_NAME: &str =
    "(?:(?![的是在住和跟與及我你他她了啊呢嗎吧要想說也都就還來去])[\\x{4e00}-\\x{9fff}]){1,2}";
pub const CHINESE_NAME_CUE: &str = "(?:我叫|我是|叫做|名叫|姓名|名字是|本名|病患|患者|病人|客戶|聯絡人|負責人|收件人|寄件人|申請人|委託人|被保險人|要保人|立書人|家屬|员工|員工|學生|学生)";
pub const CHINESE_NAME_FIELD: &str = "(?:(?:客戶|會員|病患|患者|學生|員工|家屬|聯絡人|申請人|收件人|寄件人|預約人|訂購人|報修人|通報人|承辦人|經辦人|代理人|持卡人)?姓名|名字|稱呼|預約人|訂購人|報修人|通報人|承辦人|經辦人|代理人|持卡人|聯絡窗口|聯絡人|申請人|收件人|寄件人|負責人|委託人|被保險人|要保人|客戶|病患|患者|學生|員工|家屬)";
pub const CHINESE_GIVEN_NAME_LAZY: &str =
    "(?:(?![的是在住和跟與及我你他她了啊呢嗎吧要想說也都就還來去])[\\x{4e00}-\\x{9fff}]){1,2}?";
pub const CHINESE_NAME_SEP: &str = "(?:\\s*[:：]\\s*|\\s*[是為为]\\s*)";
pub const CHINESE_NAME_ROLE: &str = "(?:預約人|訂購人|報修人|通報人|承辦人|經辦人|代理人|持卡人|申請人|收件人|寄件人|聯絡人|負責人|委託人|被保險人|要保人|客戶|病患|患者|員工|家屬)";
pub const CHINESE_NAME_VERB: &str =
    "(?:已經|已|表示|回覆|回報|簽核|核准|確認|通知|同意|取消|要求|提出|簽收)";
pub const ENGLISH_NAME_LABEL: &str = "(?i)(?<![A-Za-z])(?:contact person|contact name|requester|requestor|requested by|assigned to|assignee|reported by|reporter|customer name|patient name|applicant name|employee name|full name)";
pub const CHINESE_NOT_ORG: &str = "(?!(?:(?![的是在和跟與及我你他她了啊呢嗎吧要想說也都就還來去])[\\x{4e00}-\\x{9fff}]){1,5}?(?:門市|分行|分公司|公司|銀行|醫院|學校|大學|診所|協會|政府|部門|中心|工廠|集團|分局|辦公室|事務所|旅行社|基金會|工作室|分店|店|[縣市區鄉鎮])(?![\\x{4e00}-\\x{9fff}]))";
pub const REPEAT_NAME_LEFT: &str = "請給由讓跟和與將把向對找絡繫知醒派交傳寄謝問叫";
pub const REPEAT_NAME_RIGHT: &str =
    "的已說也在有是會將和與跟都還今明昨剛先再曾即另仍亦才又來去回打傳寄電";
pub const CHINESE_HAN: &str = r"[\x{4e00}-\x{9fff}]";
pub const CHINESE_ROLE_STRUCT: &str = "(?:來電者|來電人|致電者|承辦人員|處理人員|處理人|經手人|登記人|開戶人|帳戶持有人|帳號持有人|確認收件人|實際收件人|指派人|被指派人|受派人|受理人|辦理人|簽收人|領取人|取件人|填表人|投保人|通話對象|聯絡對象|指派對象|指派給)";
pub const CHINESE_ROLE_WEAK: &str = "(?:會員|成員|住戶|房客|房東|保戶|戶名)";
pub const CHINESE_NAME_ACTION: &str = "(?:已經|已|將|會|剛|正在|曾|來電|致電|回電|打來|來信|來訊|申請|辦理|登記|預約|領取|取件|到場|報到|簽收|簽名|簽核|核准|確認|通知|同意|取消|要求|提出|表示|回覆|回報|反映|投訴|詢問|填寫|聯絡|聯繫|負責|處理|補件|繳費|付款|匯款|親自)";
pub const CHINESE_RECIPIENT_VERB: &str = "(?:通知|聯絡|聯繫|轉交給|轉交|轉給|交給|交由|寄給|寄送給|傳給|傳送給|發給|回覆給|指派給|指派|派給|分配給|分派給|告知|提醒|詢問|致電給|致電|打電話給|打給|撥給|轉達給|知會|通報|找)";
pub const CHINESE_RECIPIENT_FOLLOW: &str = "(?:確認|處理|協助|辦理|回電|回覆|回報|簽核|核准|審核|跟進|負責|聯絡|聯繫|說明|補件|簽收|取件|到場|報到|前往|同意|知悉|查收|接手|接洽|申請|已|將|會|並)";
pub const CHINESE_CONTACT_MARK: &str =
    "(?:電話|手機|信箱|[Ee]-?mail|EMAIL|分機|LINE|Line|聯絡方式|號碼)";
pub const CHINESE_CONTACT_GAP: &str = r"[^\n。！？!?；;]{0,12}?";
pub const CHINESE_RELATION: &str = "(?:太太|先生|老婆|老公|配偶|丈夫|妻子|媽媽|爸爸|母親|父親|兒子|女兒|姊姊|姐姐|哥哥|弟弟|妹妹|孩子|同事|主管|朋友|家人|鄰居|房東|房客|室友|導師|老闆|上司|助理|秘書)";
pub const CHINESE_PERSONAL_ACTION: &str = "(?:來電|致電|回電|打電話|來信|親自|本人|臨櫃|報到|到場|簽收|取件|領取|掛號|回診|看診|報名|入住|退房|出院|入院|請假|離職|到職|報案|投訴|反映|索取|詢問|表示|說明|提出|同意|拒絕|出席|缺席|簽名|蓋章|繳費|付款|匯款|申請|辦理|登記|預約)";
pub const CHINESE_SENTENCE_START: &str = r"(?:^|[\n。！？!?；;，,、「『（(\[【:：])\s*";
pub const CHINESE_NAME_COMMON: &[&str] = &[
    "馬上", "簡單", "簡訊", "曾經", "嚴重", "嚴格", "溫度", "溫暖", "溫泉", "黃金", "夏天", "夏令",
    "周末", "週末", "周年", "王牌", "紀錄", "紀念", "施工", "何時", "藍牙", "沈默", "高速", "朱古",
];
pub const ENGLISH_NAME_SALUTATION: &str = "(?i)(?<![A-Za-z])(?:dear|hi|hello|hey|attn|attention|mr\\.?|ms\\.?|mrs\\.?|miss|regards|best regards|thanks|thank you|sincerely)(?![A-Za-z])";
pub const ENGLISH_NAME_ROLE: &str = "(?i)(?<![A-Za-z])(?:account holder|confirmed recipient|point of contact|approved by|handled by|created by|submitted by|updated by|confirmed by|owner|handler|caller|member|recipient|sender|approver|contact|poc|cc|bcc|from|to|manager|agent|host|guest|attendee|speaker|organizer|name|user|customer|client|patient|holder|payee|payer|beneficiary|signer)(?![A-Za-z])";
pub const CONTACT_FIELD_LEFT: &[&str] = &[
    "聯絡資料",
    "聯絡資訊",
    "聯絡人",
    "聯繫人",
    "聯絡窗口",
    "聯絡方式",
    "收件欄",
    "收件人",
    "寄件人",
    "姓名",
    "名字",
    "來電者",
    "報修人",
    "承辦人",
    "負責人",
    "申請人",
    "客戶",
    "會員",
    "contact",
    "name",
    "attn",
    "recipient",
    "receiver",
];
pub const CONTACT_LABEL: &str = "(?:電話|手機|聯絡電話|行動電話|分機|信箱|電子郵件|(?i:tel|mobile|phone|e-?mail)|LINE|Line|聯絡方式|聯絡)";
pub const CHINESE_ASSIGN_PREFIX: &str = "(?:交由|(?<![自經理事緣來起原因])由|煩請|麻煩|請洽)";
pub const CHINESE_ASSIGN_TIME: &str = "(?:(?:今天|明天|今日|明日|本週|本周|下週|下周|[週周][一二三四五六日]|上午|下午|晚上|稍後|隨後|之後|屆時|後續|先|再)\\s*){0,2}";
pub const CHINESE_ASSIGN_VERB: &str = "(?:負責|審閱|覆核|複核|復核|協助|接續|接手|簽核|回覆|跟進)";
pub const CHINESE_STAFF_FIELD: &str = "(?:值班人員|服務人員|現場人員|工作人員|櫃台人員|櫃檯人員|業務人員|客服人員|受益人|受款人|受贈人|收款人|受領人|收件對象)";
pub const CHINESE_POSSESSIVE_PRIVATE: &str = "的(?:電話|手機|信箱|地址|帳號|帳戶|生日|太太|先生|老婆|老公|配偶|丈夫|妻子|媽媽|爸爸|母親|父親|兒子|女兒|姊姊|姐姐|哥哥|弟弟|妹妹|孩子|家人)";
pub const ENGLISH_FULL_NAME: &str = "[A-Z][a-z]{1,15}(?:[ -][A-Z][a-z]{1,15}){1,2}";
pub const ENGLISH_CONTACT_LABEL: &str = "(?i:call ?-?back(?: contact| person| name)?|handler|handled by|contact person|contact name|point of contact|poc)";
pub const ENGLISH_CONTACT_AFTER: &str = r"(?i:tel|phone|mobile|cell|e-?mail|ext)\b\s*[:：.]?\s*";
pub const CHINESE_TASK_PREFIX: &str = "(?:交由|(?<![自經理事緣來起原因])由|請)";
pub const CHINESE_TASK_TIME: &str = "於(?:(?:本|下|這)?[週周][一二三四五六日]?|月底|月初|今天|明天|今日|明日|[0-9]{1,2}[日號]|[0-9]{1,2}月[0-9]{1,2}[日號])(?:前|內|以前|之前)";
pub const CHINESE_TASK_VERB: &str =
    "(?:覆核|複核|復核|審閱|審核|簽核|完成|回覆|回報|確認|處理|提交|送出|核對|校對)";
pub const CHINESE_LOCALITY_SHORT: &[&str] = &["林園", "林口", "楊梅", "楠梓", "新莊", "王田"];
pub const ENGLISH_NAME_ORG_WORDS: &[&str] = &[
    "Team",
    "Department",
    "Dept",
    "Desk",
    "Support",
    "Center",
    "Centre",
    "Service",
    "Services",
    "Office",
    "Bank",
    "Company",
    "Inc",
    "Ltd",
    "Corp",
    "Hotline",
    "Customer",
    "Technical",
    "Sales",
    "Billing",
    "Operations",
    "Group",
    "Division",
    "Contact",
    "Help",
];
pub const CHINESE_NAME_END: &str = "(?:(?=先生|小姐|女士|太太)|(?![\\x{4e00}-\\x{9fff}]))";
pub const CHINESE_NAME_GREETING: &str = "(?:您好|你好|早安|午安|晚安)";
pub const CHINESE_NAME_REJECT: &[&str] = &[
    "先生",
    "小姐",
    "女士",
    "太太",
    "經理",
    "主任",
    "老師",
    "醫師",
    "醫生",
    "律師",
    "教授",
    "同學",
    "總監",
    "專員",
    "工程師",
    "秘書",
    "店長",
    "校長",
    "院長",
    "局長",
    "部長",
    "科長",
    "課長",
    "組長",
    "董事",
    "客服",
    "同仁",
    "窗口",
    "代表",
    "公司",
    "銀行",
    "醫院",
    "學校",
    "大學",
    "診所",
    "協會",
    "政府",
    "部門",
    "中心",
    "門市",
    "分行",
    "工廠",
    "集團",
    "台北",
    "臺北",
    "新北",
    "桃園",
    "台中",
    "臺中",
    "台南",
    "臺南",
    "高雄",
    "基隆",
    "新竹",
    "嘉義",
    "苗栗",
    "彰化",
    "南投",
    "雲林",
    "屏東",
    "宜蘭",
    "花蓮",
    "台東",
    "臺東",
    "澎湖",
    "金門",
    "連江",
    "馬祖",
    "江西",
    "江蘇",
];
pub const CHINESE_NAME_REJECT_LAST: &str = "局處部科店行社會館院校廠所組隊團市縣區鄉鎮路街";
pub const CHINESE_NAME_TITLE: &str = "(?:先生|小姐|女士|太太|醫師|醫生|護理師|律師|會計師|老師|教授|同學|經理|主任|董事長|總經理|医生|老师|经理)";
