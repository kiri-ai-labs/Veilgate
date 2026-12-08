use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use regex::Regex;
use veilgate_core::error::GatewayError;

use super::{Finder, PersonalDataMatch};

#[derive(Debug, Clone, PartialEq)]
pub struct NerResult {
    pub entity_type: String,
    pub start: usize,
    pub end: usize,
}

pub trait NerEngine: Send + Sync {
    fn analyze(
        &self,
        text: &str,
        language: &str,
        entities: &[&str],
        score_threshold: f64,
    ) -> Vec<NerResult>;
}

const ENTITY_TYPES: &[(&str, &str, &str)] = &[("PERSON", "person_name", "PERSON_NAME")];

const PRODUCT_NAMES: &[&str] = &["kiri", "veilgate"];

static SCRIPTS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    vec![
        ("zh", Regex::new(r"[\x{3400}-\x{9fff}]").expect("valid")),
        (
            "ja",
            Regex::new(r"[\x{3040}-\x{30ff}\x{3400}-\x{9fff}]").expect("valid"),
        ),
        ("ko", Regex::new(r"[\x{ac00}-\x{d7af}]").expect("valid")),
    ]
});
static LATIN: LazyLock<Regex> = LazyLock::new(|| Regex::new("[A-Za-z]").expect("valid"));

fn split_list(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

pub fn build_ner_finder(
    language: &str,
    spacy_model: &str,
    score_threshold: f64,
    engine: Arc<dyn NerEngine>,
) -> Result<Finder, GatewayError> {
    let languages = split_list(language);
    let models = split_list(spacy_model);
    if languages.is_empty() || languages.len() != models.len() {
        return Err(GatewayError::Configuration(
            "PII_NER_LANGUAGE and PII_NER_SPACY_MODEL need the same number of comma-separated entries".into(),
        ));
    }
    let entities: Vec<&str> = ENTITY_TYPES.iter().map(|(entity, _, _)| *entity).collect();
    let products: HashSet<&str> = PRODUCT_NAMES.iter().copied().collect();

    Ok(Arc::new(move |text: &str| {
        let mut matches: Vec<PersonalDataMatch> = Vec::new();
        for code in &languages {
            let prefix = code.split('_').next().unwrap_or(code);
            let script = SCRIPTS
                .iter()
                .find(|(name, _)| *name == prefix)
                .map_or(&*LATIN, |(_, re)| re);
            if languages.len() > 1 && !script.is_match(text) {
                continue;
            }
            for result in engine.analyze(text, code, &entities, score_threshold) {
                let Some((_, data_type, label)) = ENTITY_TYPES
                    .iter()
                    .find(|(entity, _, _)| *entity == result.entity_type)
                else {
                    continue;
                };
                let Some(value) = text.get(result.start..result.end) else {
                    continue;
                };
                let overlaps = matches
                    .iter()
                    .any(|o| result.start < o.end && o.start < result.end);
                let trimmed = value.trim();
                if trimmed.chars().count() >= 2
                    && !products.contains(trimmed.to_lowercase().as_str())
                    && !overlaps
                {
                    matches.push(PersonalDataMatch::new(
                        data_type,
                        label,
                        result.start,
                        result.end,
                        value,
                    ));
                }
            }
        }
        matches.sort_by_key(|m| m.start);
        matches
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct FakeEngine {
        calls: Mutex<Vec<(String, f64, Vec<String>)>>,
    }

    impl NerEngine for FakeEngine {
        fn analyze(
            &self,
            text: &str,
            language: &str,
            entities: &[&str],
            score_threshold: f64,
        ) -> Vec<NerResult> {
            self.calls.lock().unwrap().push((
                language.to_string(),
                score_threshold,
                entities.iter().map(|e| e.to_string()).collect(),
            ));
            let mut results = Vec::new();
            for (word, entity) in [
                ("王小明", "PERSON"),
                ("台北", "LOCATION"),
                ("王", "PERSON"),
                ("Kiri", "PERSON"),
            ] {
                if let Some(start) = text.find(word) {
                    results.push(NerResult {
                        entity_type: entity.into(),
                        start,
                        end: start + word.len(),
                    });
                }
            }
            results
        }
    }

    fn languages(engine: &FakeEngine) -> Vec<String> {
        engine
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.0.clone())
            .collect()
    }

    #[test]
    fn finder_finds_names_but_not_place_names() {
        let engine = Arc::new(FakeEngine::default());
        let find = build_ner_finder("zh", "zh_core_web_sm", 0.6, engine.clone()).unwrap();

        let matches = find("我是王小明，住在台北");

        let got: Vec<_> = matches
            .iter()
            .map(|m| (m.kind.as_str(), m.label.as_str(), m.value.as_str()))
            .collect();
        assert_eq!(got, vec![("person_name", "PERSON_NAME", "王小明")]);
        let calls = engine.calls.lock().unwrap();
        assert_eq!(calls[0].1, 0.6);
        assert_eq!(calls[0].2, vec!["PERSON".to_string()]);
    }

    #[test]
    fn the_assistants_own_name_is_not_masked() {
        let find =
            build_ner_finder("en", "en_core_web_sm", 0.5, Arc::new(FakeEngine::default())).unwrap();

        assert!(find("You are Kiri, the assistant of Veilgate").is_empty());
    }

    #[test]
    fn several_languages_run_only_on_their_script() {
        let engine = Arc::new(FakeEngine::default());
        let find = build_ner_finder(
            "zh,en",
            "zh_core_web_sm,en_core_web_sm",
            0.5,
            engine.clone(),
        )
        .unwrap();

        find("王小明住在台北");
        assert_eq!(languages(&engine), vec!["zh"]);
        engine.calls.lock().unwrap().clear();
        find("王小明 met Alex in 台北");
        assert_eq!(languages(&engine), vec!["zh", "en"]);
        engine.calls.lock().unwrap().clear();
        find("just English here");
        assert_eq!(languages(&engine), vec!["en"]);
    }

    #[test]
    fn language_and_model_lists_must_match() {
        let error = build_ner_finder(
            "zh,en",
            "zh_core_web_sm",
            0.5,
            Arc::new(FakeEngine::default()),
        )
        .err()
        .unwrap();

        assert!(error.to_string().contains("same number"));
    }
}
