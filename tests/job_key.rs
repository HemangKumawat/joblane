// Adapted from tests/test_job_key.py:
// https://github.com/MadsLorentzen/ai-job-search @0f6480d
// MIT, Copyright (c) 2026 Mads Lorentzen. Full notice retained in docs/licenses/.
use super::*;

fn key(company: &str, title: &str, url: &str, expected: &str) -> String {
    let actual = make_key(company, title, url);
    assert_eq!(actual, expected);
    assert!(is_canonical(&actual));
    println!("job_key: {actual}");
    actual
}

mod slugify_cases {
    use super::*;

    #[test]
    fn basic() {
        assert_eq!(slugify("Acme Corp"), "acme-corp");
    }

    #[test]
    fn strips_punctuation_that_breaks_paths() {
        for (text, expected) in [
            ("Ops Consulting, LLC", "ops-consulting-llc"),
            (
                "Penetration Tester / Red Teamer",
                "penetration-tester-red-teamer",
            ),
            (
                "Junior Cybersecurity Analyst (OT/IoT)",
                "junior-cybersecurity-analyst-ot-iot",
            ),
        ] {
            assert_eq!(slugify(text), expected);
        }
    }

    #[test]
    fn non_latin_script_reduces_to_empty() {
        assert_eq!(slugify("시큐리온"), "");
        assert_eq!(slugify("Код Безопасности"), "");
    }

    #[test]
    fn normalization_and_ascii_removal_precede_separators() {
        for (text, expected) in [
            ("", ""),
            (" / & ", ""),
            ("A中B", "ab"),
            ("  Zürich ﬁnance Ａ１  ", "zurich-finance-a1"),
            ("Cafe\u{301}", "cafe"),
        ] {
            assert_eq!(slugify(text), expected);
        }
    }
}

mod make_key_cases {
    use super::*;

    #[test]
    fn shape() {
        key(
            "Acme Corp",
            "SOC Analyst (L2)",
            "",
            "acme-corp_soc-analyst-l2",
        );
    }

    #[test]
    fn deterministic_across_calls() {
        let title = "Cyber Intelligence Center Security Analyst with an unusually long title";
        let expected =
            "deloitte_cyber-intelligence-center-security-analyst-with-an-unusually-61949e";
        assert_eq!(
            key("Deloitte", title, "", expected),
            make_key("Deloitte", title, "")
        );
    }

    #[test]
    fn long_titles_never_collide_after_truncation() {
        let a = key(
            "Deloitte",
            "Cyber Intelligence Center Security Analyst with trailing text A",
            "",
            "deloitte_cyber-intelligence-center-security-analyst-with-trailing-tex-5c2f84",
        );
        let b = key(
            "Deloitte",
            "Cyber Intelligence Center Security Analyst with trailing text B",
            "",
            "deloitte_cyber-intelligence-center-security-analyst-with-trailing-tex-c0c6cb",
        );
        assert_ne!(a, b);
    }

    #[test]
    fn non_latin_title_falls_back_to_the_portal_job_id() {
        key(
            "SecuriON",
            "안드로이드 앱(악성코드) 분석가 채용",
            "https://kr.linkedin.com/jobs/view/x-4461771225",
            "securion_4461771225",
        );
    }

    #[test]
    fn non_latin_title_with_no_url_id_still_produces_a_canonical_key() {
        key(
            "SecuriON",
            "안드로이드 앱 분석가",
            "",
            "securion_untitled-78de3e",
        );
    }

    #[test]
    fn non_latin_company_falls_back_without_producing_a_bare_prefix() {
        key(
            "Код Безопасности",
            "Malware Analytic",
            "",
            "company-effaab_malware-analytic",
        );
    }

    #[test]
    fn one_url_keeps_one_key_when_a_non_latin_title_is_re_listed() {
        for title in ["Инженер", "инженер", "Инженер-механик"] {
            key(
                "ООО Чен",
                title,
                "https://freehire.me/jobs/inzhener-ooo-chen-hlk3qjfg",
                "company-3dc110_untitled-e9df22",
            );
        }
    }

    #[test]
    fn distinct_urls_still_get_distinct_keys() {
        let a = key(
            "ООО Чен",
            "Инженер",
            "https://freehire.me/jobs/inzhener-ooo-chen-hlk3qjfg",
            "company-3dc110_untitled-e9df22",
        );
        let b = key(
            "ООО Чен",
            "Инженер",
            "https://freehire.me/jobs/inzhener-mup-g-khabarovska-tep",
            "company-3dc110_untitled-6caa2c",
        );
        assert_ne!(a, b);
    }
}

mod mixed_script_names_keep_their_identity {
    use super::*;

    #[test]
    fn titles_sharing_a_digit_fragment_get_distinct_keys() {
        let a = key(
            "Яндекс",
            "Программист 1С",
            "https://freehire.me/jobs/programmist-1s-aaa",
            "company-6d769a_1-bb31e9",
        );
        let b = key(
            "Яндекс",
            "Аналитик 1С",
            "https://freehire.me/jobs/analitik-1s-bbb",
            "company-6d769a_1-cd17c4",
        );
        assert_ne!(a, b);
    }

    #[test]
    fn titles_sharing_a_latin_word_get_distinct_keys() {
        let a = key(
            "ООО Чен",
            "Python-разработчик",
            "https://freehire.me/jobs/python-razrabotchik-x1",
            "company-3dc110_python-fb29d7",
        );
        let b = key(
            "ООО Чен",
            "Python-аналитик",
            "https://freehire.me/jobs/python-analitik-x2",
            "company-3dc110_python-339025",
        );
        assert_ne!(a, b);
    }

    #[test]
    fn lossy_title_prefers_the_portal_numeric_id() {
        key(
            "Acme",
            "Инженер 1 категории",
            "https://kr.linkedin.com/jobs/view/x-4461771225",
            "acme_1-4461771225",
        );
    }

    #[test]
    fn companies_sharing_a_latin_word_get_distinct_keys() {
        let a = key(
            "Сбер AI",
            "ML Engineer",
            "https://example.com/1",
            "ai-d35210_ml-engineer",
        );
        let b = key(
            "Яндекс AI",
            "ML Engineer",
            "https://example.com/2",
            "ai-e2e58f_ml-engineer",
        );
        assert_ne!(a, b);
    }

    #[test]
    fn lossy_company_is_stable_across_case_and_urls() {
        key(
            "Сбер AI",
            "ML Engineer",
            "https://example.com/1",
            "ai-d35210_ml-engineer",
        );
        key(
            "сбер ai",
            "ML Engineer",
            "https://example.com/2",
            "ai-d35210_ml-engineer",
        );
    }

    #[test]
    fn empty_title_with_a_non_numeric_url_keeps_its_pre_fragment_key() {
        key(
            "Acme",
            "",
            "https://example.com/jobs/abc-xyz",
            "acme_https-example-com-jobs-abc-xyz",
        );
        key("Acme", "", "", "acme_untitled-da39a3");
    }

    #[test]
    fn latin_names_with_accents_and_ligatures_are_not_lossy() {
        key(
            "Zürich Versicherung",
            "Ingénieur ﬁnance",
            "",
            "zurich-versicherung_ingenieur-finance",
        );
    }

    #[test]
    fn latin_letters_without_a_decomposition_do_not_re_key() {
        key(
            "Ørsted A/S",
            "Senior Engineer",
            "",
            "rsted-a-s_senior-engineer",
        );
        key("Mærsk", "Søfarende", "", "mrsk_sfarende");
    }
}

mod company_fallback_direct_calls {
    use super::*;

    #[test]
    fn distinct_non_latin_companies_have_distinct_keys() {
        let keys: std::collections::HashSet<_> = [
            ("腾讯", "company-3842b6_software-engineer"),
            ("阿里巴巴", "company-4f8d0c_software-engineer"),
            ("", "unknown-company_software-engineer"),
        ]
        .into_iter()
        .map(|(company, expected)| {
            key(
                company,
                "Software Engineer",
                "https://example.com/jobs/123456",
                expected,
            )
        })
        .collect();
        assert_eq!(keys.len(), 3);
    }

    #[test]
    fn company_fallback_is_stable_across_case_normalization_and_urls() {
        for (first, second, expected) in [
            ("КОМПАНИЯ", "компания", "company-21216b_software-engineer"),
            (
                "ガンホー",
                "カ\u{3099}ンホー",
                "company-2535d9_software-engineer",
            ),
        ] {
            key(
                first,
                "Software Engineer",
                "https://example.com/jobs/123456",
                expected,
            );
            key(
                second,
                "Software Engineer",
                "https://example.com/jobs/654321",
                expected,
            );
        }
    }

    #[test]
    fn missing_company_and_existing_ascii_keys_are_unchanged() {
        for (company, expected) in [
            ("", "unknown-company_software-engineer"),
            ("  ", "unknown-company_software-engineer"),
            ("Acme Corp", "acme-corp_software-engineer"),
        ] {
            key(
                company,
                "Software Engineer",
                "https://example.com/jobs/123456",
                expected,
            );
        }
    }
}

mod canonical {
    use super::*;

    #[test]
    fn accepts_company_underscore_title() {
        assert!(is_canonical("acme-corp_soc-analyst"));
    }

    #[test]
    fn rejects_path_breaking_characters() {
        for bad in [
            "deloitte_junior-cybersecurity-analyst-(ot/iot)",
            "neverhack-estonia_penetration-tester-/-red-teamer",
            "ops-consulting,-llc_malware-analyst",
            "",
            "securion_",
        ] {
            assert!(!is_canonical(bad), "{bad:?}");
        }
    }

    #[test]
    fn rejects_extra_separators_unicode_and_controls() {
        for bad in [
            "_role",
            "company__role",
            "company_role_city",
            "-company_role",
            "company_-role",
            "Company_role",
            "company_职位",
            "company_role\n",
            "company_role\0",
            "../company_role",
            "company_role\\path",
        ] {
            assert!(!is_canonical(bad), "{bad:?}");
        }
    }
}

#[test]
fn caps_preserve_boundaries_and_hash_the_full_slug() {
    let company = "a".repeat(40);
    let title = "a".repeat(60);
    key(&company, &title, "", &format!("{company}_{title}"));
    key(
        &"a".repeat(41),
        "Role",
        "",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-52cedd_role",
    );
    key(
        &format!("{} more", "a".repeat(39)),
        "Role",
        "",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-8971be_role",
    );
    key(
        "Acme",
        &"a".repeat(61),
        "",
        "acme_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-aeab14",
    );
}

#[test]
fn non_ascii_digit_runs_are_not_portal_ids() {
    // Upstream's Unicode \d returns securion_１２３４５６ and acme_1-١٢٣٤٥٦٧ here.
    key(
        "SecuriON",
        "안드로이드 앱 분석가",
        "https://example.com/jobs/１２３４５６",
        "securion_untitled-e7a134",
    );
    key(
        "Acme",
        "Инженер 1 категории",
        "https://example.com/jobs/١٢٣٤٥٦٧",
        "acme_1-830bc7",
    );
}

#[test]
fn lowercase_diverges_from_casefold_for_sharp_s_and_final_sigma() {
    // Python casefold hashes 中strasse and 中οσ instead; keep this limit explicit.
    let sharp_s = key(
        "中Straße",
        "Software Engineer",
        "",
        "strae-192b08_software-engineer",
    );
    assert_ne!(sharp_s, "strae-c3fe2a_software-engineer");
    let sigma = key(
        "中ος",
        "Software Engineer",
        "",
        "company-0114c2_software-engineer",
    );
    assert_ne!(sigma, "company-986c0a_software-engineer");
}
