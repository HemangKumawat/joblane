// Advisory language and permit checks. Verdict tiers adapted from
// https://github.com/MadsLorentzen/ai-job-search @0f6480d (MIT).
use crate::profile::{Answer, Cefr, Profile};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

struct Rules {
    german: Regex,
    either: Regex,
    plus: Regex,
    cue: Regex,
    optional_heading: Regex,
    required_heading: Regex,
    parenthetical: Regex,
    qualifier: Regex,
    sentence_end: Regex,
    negated: Regex,
    level: Regex,
    native: Regex,
    proficiency: Regex,
    place: Regex,
    citizenship: Regex,
    national: Regex,
    welcome: Regex,
    authorization: Regex,
    clearance: Regex,
    uk: Regex,
    no_sponsorship: Regex,
    sponsorship: Regex,
}
static RULES: LazyLock<Rules> = LazyLock::new(|| {
    let re = |s: &str| Regex::new(&format!("(?i){s}")).expect("constant fit pattern");
    Rules {
        german: re(concat!(
            r"(sehr gut\w*|fließend\w*|fliessend\w*|verhandlungssicher\w*|sicher\w*|ausgezeichnet\w*|exzellent\w*|hervorragend\w*)\s+(deutsch|german)|",
            r"deutsch\w*\s*(kenntnisse)?\s*\(?\s*(mind(estens|\.)?\s*)?(auf\s+)?(niveau\s+)?(b2|c1|c2)|",
            r"(fluent|business[- ]level|business[- ]fluent|native|excellent|very good|strong|professional)\s+(command of\s+)?german|",
            r"german\s*(language)?\s*(skills|proficiency)?\s*\(?\s*(at least\s+)?(b2|c1|c2)|",
            r"(deutsch|german)\s*(\(|-|–|:)?\s*(fließend|fliessend|fluent|verhandlungssicher|muttersprach\w*|native)|",
            r"(fluency|proficiency) in (both )?(german|deutsch)|german and english (are|is) (required|a must|mandatory)|",
            r"(german|deutsch\w*)[^.\n]{0,55}(required|mandatory|essential|must|erforderlich|zwingend)"
        )),
        either: re(
            r"\b(german|deutsch)\s+(or|oder)\s+(english|englisch)\b|\b(english|englisch)\s+(or|oder)\s+(german|deutsch)\b",
        ),
        plus: re(
            r"(german|deutsch)[^.\n]{0,60}(plus|advantage|vorteil|wünschenswert|nice to have|bonus|helpful)",
        ),
        cue: re(
            r"optional|nice[- ]to[- ]have|a plus|an advantage|a bonus|preferred|ideally|wünschenswert|von vorteil",
        ),
        optional_heading: re(
            r"^\W*(nice[- ]to[- ]haves?|bonus( points)?|preferred qualifications)\W*$",
        ),
        required_heading: re(
            r"^\W*(requirements|qualifications|who you are|your profile|what you bring|what you.ll do|benefits|interview process|compensation|about us)\b",
        ),
        parenthetical: re(r"\([^()]*\)"),
        qualifier: re(r",\s*(ideally|preferably|with a preference for)\b"),
        sentence_end: re(r"[.!?;]\s+"),
        negated: re(
            r"not required|no .{0,30}required|not (a )?(requirement|necessary)|nicht erforderlich|keine .{0,30}(erforderlich|nötig)|regardless of|without regard to|^(we|our company|our team) (have|has|bring|combine)\b",
        ),
        level: re(
            r"(german|deutsch\w*)[^.!?;\n]{0,35}?\b(A1|A2|B1|B2|C1|C2)\b|\b(A1|A2|B1|B2|C1|C2)\s+(german|deutsch\w*)",
        ),
        native: re(
            r"(native|muttersprach\w*)\s+(command of\s+)?(german|deutsch\w*)|(german|deutsch\w*)\s*(\(|-|–|:)?\s*(native|muttersprach\w*)",
        ),
        proficiency: re(
            r"fluent|fließend|fliessend|verhandlungssicher|fluency|proficiency|business|professional|excellent|very good|sehr gut|sicher|ausgezeichnet|exzellent|hervorragend|strong",
        ),
        // The country and German nationality or permits are not the German language.
        place: re(
            r"\b(germany|deutschland\w*)\b|\bgerman\s+(citizen\w*|nationality|passport|residen\w*|work permit|work visa|visa)|\bdeutsch\w*\s+(staatsangehörigkeit|staatsbürgerschaft|aufenthalt\w*|arbeitserlaubnis)",
        ),
        // Group 1 marks "non-EU citizens", which is not an EU-citizenship requirement.
        citizenship: re(r"\b(non[- ]?)?(eu[- ]citizen\w*|citizens? of (an? |the )?eu\b)"),
        national: re(
            r"\bgerman citizen\w*|\bdeutsch\w*\s+(staatsangehörigkeit|staatsbürgerschaft)",
        ),
        welcome: re(r"welcome|willkommen"),
        authorization: re(
            r"authori[sz]ed to work in the (us|united states|uk|united kingdom)|right to work in the (uk|us)|swiss work permit",
        ),
        clearance: re(r"security clearance|sicherheitsüberprüfung|ü2|ü3"),
        uk: re(r"\b(uk|united kingdom)\b"),
        no_sponsorship: re(
            r"(no|without) (visa )?sponsorship|sponsorship (is )?(not available|not provided)|cannot sponsor|can.t sponsor|will not sponsor|(do|does) not sponsor|(do|does) not (offer|provide) (visa )?sponsorship|(unable|not able) to sponsor",
        ),
        sponsorship: re(
            r"(visa )?sponsorship (is )?(available|provided|offered)|(we |can |will )sponsor (work |a |your )?visas?",
        ),
    }
});

// Retain each original line as evidence while filtering optional/negated clauses.
fn required_sentences(posting: &str) -> Vec<(String, &str)> {
    let r = &*RULES;
    let mut result = vec![];
    let mut optional = false;
    for raw in posting.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if r.optional_heading.is_match(raw) {
            optional = true;
            continue;
        }
        if raw.len() < 100 && r.required_heading.is_match(raw) {
            optional = false;
        }
        if optional {
            continue;
        }
        let line = raw.replace("U.S.", "US").replace("u.s.", "us");
        let line = r
            .parenthetical
            .replace_all(&line, |c: &regex::Captures<'_>| {
                if r.cue.is_match(&c[0]) {
                    String::new()
                } else {
                    c[0].to_owned()
                }
            });
        let line = r.qualifier.split(&line).next().unwrap_or("");
        let mut start = 0;
        // Rust regex has no lookbehind: keep the punctuation, split at following whitespace.
        for (end, next) in r
            .sentence_end
            .find_iter(line)
            .map(|m| (m.start() + 1, m.end()))
            .chain(std::iter::once((line.len(), line.len())))
        {
            let sentence = line[start..end].trim();
            if !sentence.is_empty() && !r.cue.is_match(sentence) && !r.negated.is_match(sentence) {
                result.push((sentence.to_owned(), raw));
            }
            start = next;
        }
    }
    result
}
fn verdict(status: &str, quote: Option<&str>, explanation: &str) -> Value {
    json!({"status":status,"quote":quote,"explanation":explanation})
}
fn rank(level: &Cefr) -> u8 {
    match level {
        Cefr::A1 => 1,
        Cefr::A2 => 2,
        Cefr::B1 => 3,
        Cefr::B2 => 4,
        Cefr::C1 => 5,
        Cefr::C2 => 6,
        Cefr::Native => 7,
    }
}
fn country(name: &str) -> &str {
    match name.trim().to_lowercase().as_str() {
        "us" | "usa" | "u.s." | "united states" | "united states of america" => "US",
        "uk" | "united kingdom" | "great britain" => "UK",
        "ch" | "switzerland" | "schweiz" => "CH",
        _ => "",
    }
}
pub fn check(posting: &str, profile: &Profile) -> Value {
    let r = &*RULES;
    let mut language = vec![];
    let mut permit = vec![];
    let mut sponsorship_stated = false;
    let declared = profile
        .languages
        .iter()
        .find(|l| ["german", "deutsch"].contains(&l.language.trim().to_lowercase().as_str()));
    let p = &profile.work_permit;
    for (sentence, quote) in required_sentences(posting) {
        let spoken = r.place.replace_all(&sentence, "");
        if r.german.is_match(&spoken) && !r.either.is_match(&spoken) && !r.plus.is_match(&spoken) {
            let item = match declared {
                None => verdict(
                    "FAIL",
                    Some(quote),
                    "German is required but not declared in your saved profile.",
                ),
                Some(l) => {
                    let level = r.level.captures(&spoken).and_then(|c| {
                        c.get(2)
                            .or_else(|| c.get(3))
                            .map(|m| m.as_str().to_ascii_uppercase())
                    });
                    let minimum = if r.native.is_match(&spoken) {
                        7
                    } else {
                        level
                            .as_deref()
                            .map(|s| match s {
                                "A1" => 1,
                                "A2" => 2,
                                "B1" => 3,
                                "B2" => 4,
                                "C1" => 5,
                                _ => 6,
                            })
                            .unwrap_or_else(|| {
                                if r.proficiency.is_match(&spoken) {
                                    5
                                } else {
                                    0
                                }
                            })
                    };
                    let label = ["", "A1", "A2", "B1", "B2", "C1", "C2", "native"]
                        [usize::from(rank(&l.level))];
                    verdict(
                        if rank(&l.level) < minimum {
                            "FLAG"
                        } else {
                            "PASS"
                        },
                        Some(quote),
                        &format!(
                            "German {label} is declared; {}.",
                            if rank(&l.level) < minimum {
                                "the posting's stated level may be higher"
                            } else {
                                "it meets the detected requirement"
                            }
                        ),
                    )
                }
            };
            language.push(item);
        }
        let welcome = r.welcome.is_match(&sentence);
        if !welcome
            && r.citizenship
                .captures_iter(&sentence)
                .any(|c| c.get(1).is_none())
        {
            let (status, text) = match p.eu_citizen {
                Answer::Yes => ("PASS", "EU citizenship is confirmed in your profile."),
                Answer::No => ("FAIL", "EU citizenship is required; your profile says no."),
                Answer::Unspecified => (
                    "FLAG",
                    "EU citizenship is required; your citizenship is not stated.",
                ),
            };
            permit.push(verdict(status, Some(quote), text));
        }
        if !welcome && r.national.is_match(&sentence) {
            let (status, text) = match p.eu_citizen {
                Answer::Yes => (
                    "FLAG",
                    "German citizenship is required; your profile confirms EU citizenship, not German.",
                ),
                Answer::No => (
                    "FAIL",
                    "German citizenship is required; your profile says you are not an EU citizen.",
                ),
                Answer::Unspecified => (
                    "FLAG",
                    "German citizenship is required; your citizenship is not stated.",
                ),
            };
            permit.push(verdict(status, Some(quote), text));
        }
        if r.authorization.is_match(&sentence) {
            let target = if sentence.to_lowercase().contains("swiss") {
                "CH"
            } else if r.uk.is_match(&sentence) {
                "UK"
            } else {
                "US"
            };
            let (status, text) = if country(&p.country) != target {
                (
                    "FLAG",
                    "Authorization for the posting's country is not stated in your profile.",
                )
            } else {
                match p.authorized_to_work {
                    Answer::Yes => (
                        "PASS",
                        "Authorization for this country is confirmed in your profile.",
                    ),
                    Answer::No => (
                        "FAIL",
                        "Authorization for this country is required; your profile says no.",
                    ),
                    Answer::Unspecified => {
                        ("FLAG", "Authorization for this country is not stated.")
                    }
                }
            };
            permit.push(verdict(status, Some(quote), text));
        }
        if r.clearance.is_match(&sentence) {
            permit.push(verdict(
                "FLAG",
                Some(quote),
                "Clearance eligibility is not stated; review this requirement.",
            ));
        }
        if r.no_sponsorship.is_match(&sentence) {
            sponsorship_stated = true;
            let (status, text) = match p.requires_sponsorship {
                Answer::Yes => (
                    "FAIL",
                    "Your profile requires sponsorship; this posting excludes it.",
                ),
                Answer::No => (
                    "PASS",
                    "Your profile confirms that sponsorship is not required.",
                ),
                Answer::Unspecified => ("FLAG", "Your need for sponsorship is not stated."),
            };
            permit.push(verdict(status, Some(quote), text));
        } else if r.sponsorship.is_match(&sentence) {
            sponsorship_stated = true;
            permit.push(verdict(
                if matches!(p.requires_sponsorship, Answer::Unspecified) {
                    "FLAG"
                } else {
                    "PASS"
                },
                Some(quote),
                if matches!(p.requires_sponsorship, Answer::Unspecified) {
                    "The posting offers sponsorship; your need for it is not stated."
                } else {
                    "The posting offers sponsorship. Confirm its scope with the employer."
                },
            ));
        }
    }
    if language.is_empty() {
        let optional = posting
            .lines()
            .find(|line| r.plus.is_match(&r.place.replace_all(line, "")));
        language.push(if posting.trim().is_empty() {
            verdict("FLAG", None, "Posting text is not stated; language requirements cannot be checked.")
        } else if let Some(line) = optional {
            verdict("PASS", Some(line.trim()), "German is described as optional.")
        } else {
            verdict("PASS", None, "No mandatory German requirement detected. Review other language requirements in the posting.")
        });
    }
    if matches!(p.requires_sponsorship, Answer::Yes) && !sponsorship_stated {
        permit.push(verdict(
            "FLAG",
            None,
            "Your profile requires sponsorship; the posting does not state whether it sponsors.",
        ));
    }
    if permit.is_empty() {
        permit.push(verdict("FLAG", None, if posting.trim().is_empty() {
            "Posting text is not stated; permit requirements cannot be checked."
        } else {
            "No supported permit restriction detected. Sponsorship availability and any other permit requirements are not stated."
        }));
    }
    json!({"advisory_only":true,"language":language,"work_permit":permit})
}

#[cfg(test)]
mod tests {
    use super::*;
    const REQUIRED: &str = "Fließende Deutschkenntnisse (C1) erforderlich.";
    fn first(posting: &str, profile: &Profile, kind: &str) -> Value {
        check(posting, profile)[kind][0].clone()
    }
    #[test]
    fn language_levels_optional_clauses_and_original_evidence() {
        let mut p = Profile::default();
        assert_eq!(first(REQUIRED, &p, "language")["status"], "FAIL");
        assert_eq!(first(REQUIRED, &p, "language")["quote"], REQUIRED);
        p.languages.push(crate::profile::Language {
            language: " deutsch ".into(),
            level: Cefr::A1,
        });
        assert_eq!(first(REQUIRED, &p, "language")["status"], "FLAG");
        assert_eq!(
            first("C1 German required.", &p, "language")["status"],
            "FLAG"
        );
        for level in [Cefr::C1, Cefr::C2, Cefr::Native] {
            p.languages[0].level = level;
            assert_eq!(first(REQUIRED, &p, "language")["status"], "PASS");
        }
        p.languages[0].level = Cefr::C2;
        assert_eq!(
            first("Native German required.", &p, "language")["status"],
            "FLAG"
        );
        p.languages.clear();
        for optional in [
            "Sehr gute Deutschkenntnisse von Vorteil",
            "Deutsch von Vorteil",
            "Fluent German or English required.",
            "Fließend Deutsch oder Englisch erforderlich.",
            "Fluent German is not required.",
            "Deutschkenntnisse sind nicht erforderlich.",
            "Nice-to-haves\nFluent German\nBenefits\nFlexible hours.",
            "Preferred qualifications:\nGerman C1",
            "Wir bieten eine spannende Tätigkeit mit viel Abwechslung.",
            "Valid work permit for Germany required.",
            "Location: Berlin, Germany (on-site required)",
            "Arbeitsort Deutschland, Präsenz vor Ort erforderlich.",
            "German citizenship required.",
        ] {
            assert_eq!(
                first(optional, &p, "language")["status"],
                "PASS",
                "{optional}"
            );
        }
        for text in [
            "Fluent German (native preferred) required.",
            "Fluent German required, ideally native.",
            "English is preferred. Fluent German required.",
            "Nice-to-haves\nEnglish\nRequirements\nFluent German required.",
            "Fluent German required for our office in Germany.",
        ] {
            assert_eq!(first(text, &p, "language")["status"], "FAIL", "{text}");
        }
    }
    #[test]
    fn permit_answers_never_infer_unknown_citizenship_or_authorization() {
        let mut p = Profile::default();
        let eu = "EU citizenship required.";
        for (answer, expected) in [
            (Answer::Unspecified, "FLAG"),
            (Answer::No, "FAIL"),
            (Answer::Yes, "PASS"),
        ] {
            p.work_permit.eu_citizen = answer;
            let v = first(eu, &p, "work_permit");
            assert_eq!(v["status"], expected);
            assert_eq!(v["quote"], eu);
        }
        for welcome in [
            "Non-EU citizens are welcome to apply.",
            "We welcome applications from EU and non-EU citizens.",
            "Non-EU citizens need a residence permit.",
        ] {
            assert_eq!(
                first(welcome, &p, "work_permit")["explanation"],
                "No supported permit restriction detected. Sponsorship availability and any other permit requirements are not stated.",
                "{welcome}"
            );
        }
        for (answer, expected) in [
            (Answer::Unspecified, "FLAG"),
            (Answer::No, "FAIL"),
            (Answer::Yes, "FLAG"),
        ] {
            p.work_permit.eu_citizen = answer;
            for text in [
                "German citizenship required.",
                "Deutsche Staatsangehörigkeit erforderlich.",
            ] {
                assert_eq!(first(text, &p, "work_permit")["status"], expected, "{text}");
            }
        }
        assert_eq!(
            first("Security clearance required.", &p, "work_permit")["status"],
            "FLAG"
        );
        for (place, text) in [
            ("US", "Authorized to work in the U.S. required."),
            ("United Kingdom", "Right to work in the UK required."),
            ("Schweiz", "Swiss work permit required."),
        ] {
            p.work_permit.country = place.into();
            for (answer, expected) in [
                (Answer::Unspecified, "FLAG"),
                (Answer::No, "FAIL"),
                (Answer::Yes, "PASS"),
            ] {
                p.work_permit.authorized_to_work = answer;
                assert_eq!(first(text, &p, "work_permit")["status"], expected);
            }
        }
        p.work_permit.country.clear();
        assert_eq!(
            first("Right to work in the US required.", &p, "work_permit")["status"],
            "FLAG"
        );
        p.work_permit.requires_sponsorship = Answer::Yes;
        let offered = first("Visa sponsorship available.", &p, "work_permit");
        assert_eq!(offered["status"], "PASS");
        assert_eq!(offered["quote"], "Visa sponsorship available.");
        let silent = first("Python experience required.", &p, "work_permit");
        assert_eq!(silent["status"], "FLAG");
        assert!(silent["quote"].is_null());
        assert!(
            silent["explanation"]
                .as_str()
                .unwrap()
                .contains("does not state")
        );
        let no = "No visa sponsorship available.";
        for text in [
            no,
            "We are unable to sponsor visas.",
            "We do not offer visa sponsorship.",
        ] {
            assert_eq!(first(text, &p, "work_permit")["status"], "FAIL", "{text}");
        }
        p.work_permit.requires_sponsorship = Answer::Unspecified;
        assert_eq!(first(no, &p, "work_permit")["status"], "FLAG");
        assert_eq!(
            first("EU citizenship preferred.", &p, "work_permit")["status"],
            "FLAG"
        );
        assert_eq!(first("", &p, "language")["status"], "FLAG");
        assert_eq!(check(eu, &p)["advisory_only"], true);
    }
}
