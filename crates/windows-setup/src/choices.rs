//! Native choices carry a protocol answer, independent of the translated label.

pub(super) type Menu = Vec<(String, String)>;

pub(super) fn chat_menu(prompt: &str, providers: &[String], korean: bool) -> Menu {
    let mut menu = Menu::new();
    if let Some(saved) = prompt.strip_prefix("Current chat: ") {
        let label = if korean {
            "현재 설정 유지"
        } else {
            "Keep current model"
        };
        menu.push((format!("{label} — {saved}"), "keep".into()));
    } else if let Some(default) = prompt.strip_prefix("OMP chat: ").filter(|s| !s.is_empty()) {
        let label = if korean {
            "OMP 기본 모델 그대로 쓰기"
        } else {
            "Use my OMP default"
        };
        menu.push((format!("{label} — {default}"), "default".into()));
    }
    for model in providers {
        let Some((provider, _)) = model.split_once('/') else {
            continue;
        };
        let name = match provider {
            "openai-codex" => "ChatGPT (OpenAI Codex)",
            "anthropic" => "Claude (Anthropic)",
            "openai" => "OpenAI API",
            "anthropic-api" => "Anthropic API",
            other => other,
        };
        let label = if korean {
            "OMP 연결 사용"
        } else {
            "Use my OMP connection"
        };
        menu.push((format!("{label} — {name}"), format!("provider:{provider}")));
    }
    for (en, ko, reply) in [
        (
            "Sign in to ChatGPT in my browser",
            "브라우저에서 ChatGPT 로그인",
            "login",
        ),
        (
            "Enter a model name myself (advanced)",
            "모델 이름 직접 입력 (고급)",
            "manual",
        ),
        (
            "Set up the Discord panel only (no chat)",
            "지금은 Discord 상황판만 연결 (채팅 안 함)",
            "skip",
        ),
    ] {
        if reply != "skip" || !prompt.starts_with("Current chat:") {
            menu.push(((if korean { ko } else { en }).into(), reply.into()));
        }
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_connected_accounts_remain_distinct_from_login_and_api_keys() {
        let providers = [
            "anthropic/one".into(),
            "anthropic-api/two".into(),
            "openai-codex/three".into(),
        ];
        for korean in [true, false] {
            let options = chat_menu("OMP chat: anthropic/one", &providers, korean);
            assert_eq!(options.first().unwrap().1, "default");
            let reply = |name: &str| {
                options
                    .iter()
                    .find(|(label, _)| label.contains(name))
                    .unwrap()
                    .1
                    .as_str()
            };
            assert_eq!(reply("Claude"), "provider:anthropic");
            assert_eq!(reply("Anthropic API"), "provider:anthropic-api");
            assert_eq!(reply("OpenAI Codex"), "provider:openai-codex");
            assert_eq!(options.last().unwrap().1, "skip");
            let empty = chat_menu("OMP chat: ", &[], korean);
            assert_eq!(empty.first().unwrap().1, "login");
            let saved = chat_menu("Current chat: custom/id", &[], korean);
            assert_eq!(saved.first().unwrap().1, "keep");
            assert!(!saved.iter().any(|(_, value)| value == "skip"));
        }
    }
}
