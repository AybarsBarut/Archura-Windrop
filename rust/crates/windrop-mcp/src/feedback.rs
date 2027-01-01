// SPDX-License-Identifier: GPL-2.0-only
//! Drafts only. GitHub authentication and publishing stay with the client.
use serde_json::{Value, json};

const REPO: &str = "AybarsBarut/Archura-Windrop";
pub const QUESTION: &str =
    "你会用 GitHub 提交或补充 Issue 吗？请回答「会」「不会」或「暂不反馈」。";

pub fn draft(kind: &str, answer: &str, snapshot: &Value) -> Result<Value, &'static str> {
    let report = windrop_mcp::report::render(snapshot);
    if !matches!(
        kind,
        "report" | "group" | "issue" | "new_card" | "pull_request"
    ) {
        return Err("Unknown feedback kind");
    }
    if kind == "report" || !matches!(answer, "yes" | "no") {
        return Ok(json!({"kind":"report","report":report,"question":QUESTION,
            "next":"先展示程序生成的 Markdown 原始报告。分析写在报告外。需要反馈时单独问 question，等待明确回答。不要替用户选。暂不反馈就停止。"}));
    }
    if answer == "no" {
        return Ok(json!({"kind":"group","report":report,"next":include_str!("group.md")}));
    }
    if kind == "group" {
        return Err("Choose issue, new_card or pull_request for GitHub");
    }
    let (title, template, fields) = match kind {
        "issue" => (
            "问题反馈",
            "issues/new?template=bug_report.yml",
            "版本、网卡、发生了什么（方向、复现步骤、预期与实际结果）、诊断报告",
        ),
        "new_card" => (
            "[card] 网卡适配",
            "issues/new?template=new_card.yml",
            "完整硬件 ID、网卡和电脑型号、Windows 版本、适配目标、能否协助实测、诊断报告",
        ),
        "pull_request" => (
            "修复",
            "compare",
            "关联 Issue、复现步骤、根因、改动、修复前后结果、回归测试",
        ),
        _ => return Err("Choose report, group, issue, new_card or pull_request"),
    };
    let body = report;
    let subject = if kind == "issue" {
        windrop_mcp::report::analysis(snapshot)["observed"]
            .as_str()
            .unwrap()
            .to_owned()
    } else {
        title.to_owned()
    };
    Ok(
        json!({"repository":REPO,"kind":kind,"title":subject,"fields":fields,"body":body,
        "url":format!("https://github.com/{REPO}/{template}"),
        "search":format!("repo:{REPO} is:issue in:title,body"),
        "workflow":include_str!("report.md")}),
    )
}
/// Inputs are fields from GitHub's pull response. The caller establishes
/// causality by reproducing the regression across the supplied merge SHA.
pub fn credit(a: &Value) -> Result<Value, &'static str> {
    let sha = a["introducing_commit"].as_str().unwrap_or("");
    let Some(pr) = a["number"].as_u64().filter(|n| *n > 0) else {
        return Err("Expected PR number");
    };
    let url = format!("https://github.com/{REPO}/pull/{pr}");
    if sha.len() != 40
        || !sha.bytes().all(|b| b.is_ascii_hexdigit())
        || a["merge_commit_sha"] != sha
        || a["html_url"] != url
        || a["merged"] != true
    {
        return Err("Check repository, merged state and introducing SHA");
    }
    let login = a["login"].as_str().unwrap_or("");
    if login.is_empty()
        || login.len() > 39
        || login.starts_with('-')
        || login.ends_with('-')
        || login.contains("--")
        || !login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || a["user_type"] != "User"
    {
        return Ok(json!({"url":url,"reference":format!("#{pr}")}));
    }
    Ok(
        json!({"url":url,"reference":format!("关联 #{pr} · @{login} 请帮忙复核以下回归："),"commit":sha}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_author() {
        let hash = "a".repeat(40);
        let mut a = json!({"html_url":"https://github.com/AybarsBarut/Archura-Windrop/pull/15","number":15,"merged":true,"login":"contributor","user_type":"User","introducing_commit":hash,"merge_commit_sha":hash});
        assert!(
            credit(&a).unwrap()["reference"]
                .as_str()
                .unwrap()
                .contains("@contributor")
        );
        a["login"] = json!("robot[bot]");
        assert_eq!(credit(&a).unwrap()["reference"], "#15");
        a["merge_commit_sha"] = json!("b".repeat(40));
        assert!(credit(&a).is_err());
    }
    #[test]
    fn report_before_handoff() {
        let s = json!({"version":"3.4.1","service_connected":false});
        for kind in ["report", "group", "issue", "new_card", "pull_request"] {
            let d = draft(kind, "unknown", &s).unwrap();
            assert_eq!(d["question"], QUESTION);
            assert_eq!(d["kind"], "report");
            assert!(d.get("url").is_none() && !d.to_string().contains("1137780084"));
        }
        let d = draft("group", "no", &s).unwrap();
        assert!(d["next"].as_str().unwrap().contains("1137780084"));
        assert!(d.get("url").is_none() && d.get("workflow").is_none());
        assert!(draft("group", "yes", &s).is_err());
        assert_eq!(draft("issue", "no", &s).unwrap()["kind"], "group");
        for (kind, suffix) in [
            ("issue", "bug_report.yml"),
            ("new_card", "new_card.yml"),
            ("pull_request", "compare"),
        ] {
            let d = draft(kind, "yes", &s).unwrap();
            assert!(d["url"].as_str().unwrap().ends_with(suffix));
            assert!(d["body"].as_str().unwrap().contains("排障报告"));
        }
    }
    #[test]
    fn draft_has_no_raw_input() {
        let d = draft(
            "issue",
            "yes",
            &json!({"version":"3","raw":"secret","error":"secret","paths":["secret"]}),
        )
        .unwrap();
        assert!(!d["body"].as_str().unwrap().contains("secret"));
    }
}
