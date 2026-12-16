use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::TryRecvError;
use std::thread::{self, JoinHandle};

use winsafe::{self as win, co, gui, prelude::*};

use super::onboarding::{Completion, Event, Guide, Session, installed_version};
use super::{ARGUMENTS, FIXTURE, Installation, TITLE, install};
use crate::choices::{Menu, chat_menu};

static KOREAN: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
    matches!(
        win::HKEY::CURRENT_USER.RegGetValue(
            Some(r"Control Panel\International"),
            Some("LocaleName"),
            co::RRF::RT_REG_SZ,
        ),
        Ok(win::RegistryValue::Sz(name)) if name.starts_with("ko-")
    )
});

fn tr<'a>(en: &'a str, ko: &'a str) -> &'a str {
    if *KOREAN { ko } else { en }
}

const TIMER: usize = 1;
const WIDTH: i32 = 620;
const HEIGHT: i32 = 514;
const FOOTER: i32 = 459;
const LOG_LIMIT: usize = 16 * 1024;
const HIDDEN: co::WS = co::WS::CHILD;

fn welcome() -> &'static str {
    tr(
        "Connect your AI to a Discord server you manage.\r\nNo administrator access or commands needed.",
        "내 AI와 대화할 Discord 서버를 준비하세요. 서버를 관리할 수 있어야 해요.\r\nPC 관리자 권한이나 명령어는 필요 없어요.",
    )
}

fn next_steps() -> &'static str {
    tr(
        "1.  Choose an AI account. You can reuse your OMP sign-in.\r\n\r\n2.  Create or connect a Discord bot. We’ll show you where to click.\r\n\r\n3.  Save your choices and check whether chat is ready.",
        "1.  AI 계정을 골라요. OMP에 연결한 구독을 그대로 쓸 수 있어요.\r\n\r\n2.  Discord 봇을 만들거나 연결해요. 누를 곳을 알려 드릴게요.\r\n\r\n3.  설정을 저장하고 채팅할 준비가 됐는지 확인해요.",
    )
}

fn options(values: &[(&str, &str, &str)]) -> Menu {
    values
        .iter()
        .map(|&(en, ko, value)| (tr(en, ko).into(), value.into()))
        .collect()
}

fn newer_setup(installed: &str, arguments: &str) -> bool {
    fn version(value: &str) -> Option<[u32; 3]> {
        let core = value.trim_start_matches('v').split('-').next()?;
        let mut parts = core.split('.');
        Some([
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
        ])
    }
    let Some(tag) = arguments
        .strip_prefix("-Tag '")
        .and_then(|tag| tag.strip_suffix('\''))
    else {
        return false;
    };
    matches!((version(installed), version(tag)), (Some(old), Some(new)) if new > old)
}

#[test]
fn offers_an_update_only_for_a_newer_release() {
    assert!(newer_setup("0.2.9", "-Tag 'v0.2.19'"));
    assert!(!newer_setup("0.2.19", "-Tag 'v0.2.19'"));
    assert!(!newer_setup("0.3.0", "-Tag 'v0.2.19'"));
    assert!(!newer_setup("0.2.18", "-NoPath -From 'fixture'"));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Install,
    Installing,
    InstallFailed,
    Connect,
    Connecting,
    Choice,
    PlainPrompt,
    SecretPrompt,
    Apply,
    Acknowledge,
    CodexRequired,
    ConnectFailed,
    Unconfirmed,
    Finish,
    Stopping,
}

impl Stage {
    fn can_connect(self) -> bool {
        matches!(
            self,
            Self::Connect | Self::ConnectFailed | Self::Unconfirmed
        )
    }
}

struct Wizard {
    step: gui::Label,
    status: gui::Label,
    next_steps: gui::Label,
    details: gui::Label,
    activity: gui::Edit,
    question: gui::Label,
    choices: gui::ComboBox,
    models: Vec<String>,
    menu: Menu,
    plain: gui::Edit,
    secret: gui::Edit,
    sign_in: gui::CheckBox,
    link: gui::Button,
    update: gui::Button,
    close: gui::Button,
    action: gui::Button,
    stage: Stage,
    installer: Option<JoinHandle<Installation>>,
    installed: Option<Installation>,
    session: Option<Session>,
    log: String,
    notice: String,
    guide: Option<Guide>,
    completion: Option<Completion>,
    fault: Option<&'static str>,
}

impl Wizard {
    fn new(window: &gui::WindowMain) -> Self {
        brand(window);
        let action = gui::Button::new(
            window,
            gui::ButtonOpts {
                text: tr("&Install", "설치"),
                position: gui::dpi(WIDTH - 188, FOOTER),
                width: gui::dpi_x(164),
                height: gui::dpi_y(32),
                control_style: co::BS::DEFPUSHBUTTON,
                // IsDialogMessage routes Enter from a single-line edit to IDOK.
                ctrl_id: co::DLGID::OK.raw(),
                ..Default::default()
            },
        );
        Self {
            action,
            step: label(
                window,
                tr("Step 1 of 3  •  Install", "1 / 3  •  설치"),
                83,
                24,
                true,
            ),
            status: label(window, welcome(), 111, 48, true),
            next_steps: label(window, next_steps(), 180, 152, true),
            details: label(window, "Setup details", 206, 18, false),
            activity: gui::Edit::new(
                window,
                gui::EditOpts {
                    position: gui::dpi(24, 226),
                    width: gui::dpi_x(WIDTH - 48),
                    height: gui::dpi_y(98),
                    control_style: co::ES::MULTILINE | co::ES::AUTOVSCROLL | co::ES::READONLY,
                    window_style: HIDDEN | co::WS::TABSTOP | co::WS::VSCROLL,
                    ..Default::default()
                },
            ),
            question: label(window, "", 332, 59, false),
            menu: Menu::new(),
            models: Vec::new(),
            choices: gui::ComboBox::new(
                window,
                gui::ComboBoxOpts {
                    position: gui::dpi(24, 395),
                    width: gui::dpi_x(WIDTH - 48),
                    control_style: co::CBS::DROPDOWNLIST,
                    window_style: HIDDEN | co::WS::TABSTOP | co::WS::VSCROLL,
                    ..Default::default()
                },
            ),
            plain: edit(window, co::ES::AUTOHSCROLL),
            secret: edit(window, co::ES::AUTOHSCROLL | co::ES::PASSWORD),
            sign_in: gui::CheckBox::new(
                window,
                gui::CheckBoxOpts {
                    text: tr(
                        "Start Cataly when I sign in to Windows",
                        "Windows에 로그인할 때 Cataly 자동 실행",
                    ),
                    position: gui::dpi(24, 365),
                    size: gui::dpi(480, 28),
                    window_style: HIDDEN | co::WS::TABSTOP,
                    ..Default::default()
                },
            ),
            link: button(window, "", 24, 162, 198, false),
            update: button(window, "&Install / Update", 24, FOOTER, 176, false),
            close: button(window, tr("Cancel", "취소"), WIDTH - 320, FOOTER, 124, true),
            stage: Stage::Install,
            installer: None,
            installed: None,
            session: None,
            log: String::new(),
            notice: String::new(),
            guide: None,
            completion: None,
            fault: None,
        }
    }

    fn initialize(&mut self) -> win::AnyResult<()> {
        self.plain.limit_text(Some(1024));
        self.secret.limit_text(Some(1024));
        // Win32 includes the expanded list in the control's requested height.
        self.choices.hwnd().SetWindowPos(
            win::HwndPlace::None,
            win::POINT::default(),
            win::SIZE::with(gui::dpi_x(WIDTH - 48), gui::dpi_y(244)),
            co::SWP::NOMOVE | co::SWP::NOZORDER | co::SWP::NOACTIVATE,
        )?;
        if !FIXTURE && let Some(version) = installed_version() {
            self.installed = Some(Ok(String::new()));
            if ARGUMENTS.is_some_and(|args| newer_setup(&version, args)) {
                self.status.hwnd().SetWindowText(tr("Update Cataly, then review chat and voice. Your existing settings and sign-ins are kept.", "먼저 Cataly를 업데이트해요. 기존 설정과 로그인은 유지돼요."))?;
                self.action
                    .hwnd()
                    .SetWindowText(tr("&Update", "업데이트"))?;
            } else {
                self.screen(Stage::Connect)?;
            }
            self.action.hwnd().SetFocus();
        } else {
            self.sign_in.set_check(true);
        }
        Ok(())
    }

    fn labels(&self, stage: Stage) -> (&'static str, &'static str, &'static str, &'static str) {
        match stage {
            Stage::Install => (
                "Install",
                welcome(),
                tr("&Install", "설치"),
                tr("Cancel", "취소"),
            ),
            Stage::Installing => (
                "Install",
                tr(
                    "Checking the signed release and installing Cataly. Please wait.",
                    "설치 파일이 안전한지 확인하고 Cataly를 설치하고 있어요.",
                ),
                "&Install",
                "",
            ),
            Stage::InstallFailed => (
                "Install",
                tr(
                    "Installation stopped. Check the reason below. Keep your CatalyData folder.",
                    "설치가 멈췄어요. 아래 이유를 확인하세요. 설정이 든 CatalyData 폴더는 지우지 마세요.",
                ),
                tr("&Retry", "다시 시도"),
                tr("Close", "닫기"),
            ),
            Stage::Connect => (
                "Connect",
                tr(
                    "Cataly is installed. Choose Connect Discord to set up chat. Voice is optional.",
                    "설치됐어요. ‘Discord 연결’을 누르면 AI 계정부터 고를 수 있어요. 음성 통화는 선택 사항이에요.",
                ),
                tr("&Connect Discord", "Discord 연결"),
                tr("Skip for now", "나중에"),
            ),
            Stage::Connecting | Stage::Choice | Stage::PlainPrompt | Stage::Acknowledge => (
                "Connect",
                tr(
                    "Keep this window open while we connect your account and Discord.",
                    "계정과 Discord를 연결하는 동안 이 창을 열어 두세요.",
                ),
                tr("&Continue", "다음"),
                tr("Stop Setup", "설정 중단"),
            ),
            Stage::CodexRequired => (
                "Connect",
                tr(
                    "For voice, install Codex CLI separately or skip this step for text chat.",
                    "음성 통화는 Codex CLI를 따로 설치해야 해요. 글로만 대화하려면 건너뛰세요.",
                ),
                tr("&Check again", "다시 확인"),
                tr("Stop Setup", "설정 중단"),
            ),
            Stage::SecretPrompt => (
                "Connect",
                tr(
                    "Open the portal below. Choose New Application → Create (or an existing app), then Bot → Reset Token → Copy.",
                    "아래 버튼을 눌러 New Application → Create로 앱을 만들거나 기존 앱을 선택하세요. Bot → Reset Token → Copy 순서로 누르세요.",
                ),
                tr("&Continue", "다음"),
                tr("Stop Setup", "설정 중단"),
            ),
            Stage::Apply => (
                "Connect",
                tr(
                    "Review your choices. Saving starts Cataly in the background. Chat uses the selected account.",
                    "아래 내용을 확인하세요. 저장하면 Cataly가 실행돼요. 채팅은 선택한 계정의 사용량을 써요.",
                ),
                tr("&Apply", "저장하고 시작"),
                tr("Stop Setup", "설정 중단"),
            ),
            Stage::ConnectFailed => (
                "Connect",
                tr(
                    "Setup stopped. Cataly is still installed. Check the reason below, then retry.",
                    "연결이 멈췄어요. Cataly는 설치된 상태예요. 아래 이유를 확인한 뒤 다시 시도하세요.",
                ),
                tr("&Retry", "다시 시도"),
                tr("Close", "닫기"),
            ),
            Stage::Unconfirmed => (
                "Connect",
                tr(
                    "Cataly started but we could not confirm the Discord panel. Check the details below.",
                    "Cataly는 실행됐지만 Discord 상황판을 확인하지 못했어요. 아래 내용을 확인하세요.",
                ),
                tr("&Retry", "다시 시도"),
                tr("Close", "닫기"),
            ),
            Stage::Finish => ("Finish", self.result_text(), tr("&Finish", "마침"), ""),
            Stage::Stopping => (
                "Connect",
                tr(
                    "Stopping setup. Saved changes are kept.",
                    "설정을 중단하고 있어요. 저장한 내용은 유지돼요.",
                ),
                "",
                "",
            ),
        }
    }

    fn result_text(&self) -> &'static str {
        if self.notice.lines().any(|s| s.starts_with("Chat ready:")) {
            tr(
                "Chat is ready. Send a message in your home channel (usually #cataly). The panel is for status only.",
                "채팅할 준비가 됐어요. 대화방(보통 #cataly)에 말을 걸어 보세요. 상황판은 상태를 보는 곳이에요.",
            )
        } else if self
            .notice
            .lines()
            .any(|s| s.starts_with("Chat unavailable:"))
        {
            tr(
                "Discord panel connected. Chat is off. Reopen Setup to turn it on.",
                "Discord 상황판만 연결됐어요. 채팅을 켜려면 설치 프로그램을 다시 열어 주세요.",
            )
        } else {
            tr(
                "Discord panel connected. Chat is not confirmed yet. Check the details below.",
                "Discord 상황판은 연결됐지만 아직 채팅 준비를 확인하지 못했어요. 아래 내용을 확인하세요.",
            )
        }
    }

    fn screen(&mut self, stage: Stage) -> win::AnyResult<()> {
        let (step, status, action, close) = self.labels(stage);
        let number = match step {
            "Install" => 1,
            "Finish" => 3,
            _ => 2,
        };
        self.stage = stage;
        let title = match number {
            1 => "설치",
            3 => "연결 결과",
            _ => "계정과 Discord 연결",
        };
        self.step.hwnd().SetWindowText(&if *KOREAN {
            format!("{number} / 3  •  {title}")
        } else {
            format!("Step {number} of 3  •  {step}")
        })?;
        self.status.hwnd().SetWindowText(status)?;
        self.action.hwnd().SetWindowText(action)?;
        self.close.hwnd().SetWindowText(close)?;
        self.details
            .hwnd()
            .SetWindowText(if stage == Stage::Finish {
                tr("Connection details", "연결 결과")
            } else {
                tr("Setup details", "진행 상황")
            })?;
        self.update
            .hwnd()
            .SetWindowText(if stage == Stage::CodexRequired {
                tr("&Skip voice changes", "음성 설정 건너뛰기")
            } else {
                tr("&Install / Update", "설치 복구 / 업데이트")
            })?;
        self.refresh_controls(!action.is_empty(), !close.is_empty());
        self.update_link()
    }

    fn refresh_controls(&self, show_action: bool, show_close: bool) {
        let stage = self.stage;
        show(self.action.hwnd(), show_action);
        self.action
            .hwnd()
            .EnableWindow(!matches!(stage, Stage::Installing | Stage::Connecting));
        show(self.close.hwnd(), show_close);
        let can_connect = stage.can_connect();
        show(
            self.update.hwnd(),
            can_connect || stage == Stage::CodexRequired,
        );
        show(
            self.next_steps.hwnd(),
            matches!(stage, Stage::Install | Stage::Connect),
        );
        let show_details = matches!(
            stage,
            Stage::InstallFailed
                | Stage::Connecting
                | Stage::Choice
                | Stage::PlainPrompt
                | Stage::SecretPrompt
                | Stage::Apply
                | Stage::Acknowledge
                | Stage::CodexRequired
                | Stage::ConnectFailed
                | Stage::Unconfirmed
                | Stage::Stopping
        ) || stage == Stage::Finish && !self.log.is_empty();
        show(self.details.hwnd(), show_details);
        show(self.activity.hwnd(), show_details);
        show(
            self.question.hwnd(),
            matches!(
                stage,
                Stage::Choice
                    | Stage::PlainPrompt
                    | Stage::SecretPrompt
                    | Stage::Apply
                    | Stage::Acknowledge
                    | Stage::CodexRequired
            ),
        );
        show(self.plain.hwnd(), stage == Stage::PlainPrompt);
        show(self.choices.hwnd(), stage == Stage::Choice);
        show(self.secret.hwnd(), stage == Stage::SecretPrompt);
        show(self.sign_in.hwnd(), can_connect);
    }

    fn update_link(&self) -> win::AnyResult<()> {
        let label = if self.stage == Stage::Finish {
            tr("Open Discord Panel", "Discord 상황판 열기")
        } else if self.stage == Stage::CodexRequired {
            tr("Codex installation guide", "Codex 설치 방법")
        } else if self.stage == Stage::Stopping {
            ""
        } else {
            match &self.guide {
                Some(Guide::Portal) => tr("Discord Developer Portal", "Discord 봇 만들기"),
                Some(Guide::Invite(_)) => tr("Invite bot", "내 서버에 봇 초대"),
                None => "",
            }
        };
        self.link.hwnd().SetWindowText(label)?;
        show(self.link.hwnd(), !label.is_empty());
        Ok(())
    }

    fn link_url(&self) -> Option<&str> {
        if self.stage == Stage::CodexRequired {
            return Some("https://developers.openai.com/codex/cli/");
        }
        if self.stage == Stage::Finish {
            if let Some(Completion::Panel(url)) = &self.completion {
                return Some(url);
            }
            None
        } else {
            self.guide.as_ref().map(Guide::url)
        }
    }

    fn action(&mut self) -> win::AnyResult<bool> {
        match self.stage {
            Stage::Install | Stage::InstallFailed => self.begin_install()?,
            Stage::Connect | Stage::ConnectFailed | Stage::Unconfirmed => self.connect()?,
            Stage::Choice => {
                let Some((_, value)) = self
                    .choices
                    .items()
                    .selected_index()
                    .and_then(|i| self.menu.get(i as usize))
                else {
                    self.question.hwnd().SetWindowText(tr(
                        "Choose an option from the list first.",
                        "아래 목록을 눌러 하나를 골라 주세요.",
                    ))?;
                    return Ok(false);
                };
                let answer = value.clone();
                self.choices.items().delete_all();
                self.menu.clear();
                self.send_answer(answer)?;
            }
            Stage::PlainPrompt | Stage::SecretPrompt => self.answer()?,
            Stage::Apply => self.send_answer("y".into())?,
            Stage::Acknowledge => self.send_answer(String::new())?,
            Stage::CodexRequired => self.send_answer("retry".into())?,
            Stage::Finish => return Ok(true),
            Stage::Installing | Stage::Connecting | Stage::Stopping => {}
        }
        Ok(false)
    }

    fn begin_install(&mut self) -> win::AnyResult<()> {
        match thread::Builder::new().spawn(install) {
            Ok(worker) => {
                self.installer = Some(worker);
                self.screen(Stage::Installing)?;
            }
            Err(err) => {
                self.complete_install(Err(format!("Cannot start the signed installer: {err}")))?;
            }
        }
        Ok(())
    }

    fn complete_install(&mut self, result: Installation) -> win::AnyResult<bool> {
        let stage = match &result {
            Ok(_) if !FIXTURE => Stage::Connect,
            Ok(_) => {
                self.installed = Some(result);
                // Preserve the fixture's install-only completion message.
                return Ok(true);
            }
            Err(error) => {
                self.log.clear();
                self.append_log(error);
                self.redraw_log()?;
                Stage::InstallFailed
            }
        };
        self.installed = Some(result);
        self.screen(stage)?;
        self.action.hwnd().SetFocus();
        Ok(false)
    }

    fn connect(&mut self) -> win::AnyResult<()> {
        self.choices.items().delete_all();
        self.menu.clear();
        self.models.clear();
        self.guide = None;
        self.completion = None;
        self.fault = None;
        self.log.clear();
        self.notice.clear();
        self.redraw_log()?;
        match Session::start(self.sign_in.is_checked()) {
            Ok(session) => {
                self.session = Some(session);
                self.screen(Stage::Connecting)?;
                self.activity.hwnd().SetFocus();
            }
            Err(err) => {
                self.complete_connect(Err(format!("Cannot start Discord setup: {err}")))?;
            }
        }
        Ok(())
    }

    fn answer(&mut self) -> win::AnyResult<()> {
        let edit = if self.stage == Stage::SecretPrompt {
            &self.secret
        } else {
            &self.plain
        };
        let answer = edit.text()?;
        if answer.contains(['\r', '\n']) {
            self.question
                .hwnd()
                .SetWindowText("Enter your answer on one line.")?;
            return Ok(());
        }
        edit.set_text("")?;
        self.send_answer(answer)
    }

    fn send_answer(&mut self, answer: String) -> win::AnyResult<()> {
        if self
            .session
            .as_ref()
            .is_none_or(|session| !session.answer(answer))
        {
            self.append_log("Cataly closed before it could receive the answer.");
            self.redraw_log()?;
        }
        self.screen(Stage::Connecting)?;
        self.activity.hwnd().SetFocus();
        Ok(())
    }

    fn choice(&mut self, question: &str, hint: &str, select: Option<u32>) -> win::AnyResult<()> {
        for (label, _) in &self.menu {
            self.choices.items().add(&[label.as_str()])?;
        }
        self.choices.items().select(select);
        self.models.clear();
        self.display_prompt(Stage::Choice, question, Some(hint))
    }

    fn omp_prompt(&mut self, text: &str) -> win::AnyResult<()> {
        self.append_log(text);
        self.menu = options(&[
            ("Set up OMP for chat", "채팅에 쓸 OMP 준비하기", "yes"),
            ("Skip OMP setup", "OMP 설정 건너뛰기", "skip"),
        ]);
        if text.starts_with("Use local OMP?") {
            self.choice(
                tr(
                    "Use the copy already on this computer?",
                    "이 컴퓨터에 있는 OMP를 사용할까요?",
                ),
                tr(
                    "OMP connects your AI account to Discord.",
                    "OMP는 AI 계정을 Discord와 연결해 주는 프로그램이에요.",
                ),
                Some(0),
            )
        } else {
            self.choice(
                tr("Download OMP for chat? You can also set up just the panel.", "채팅에 필요한 OMP를 받을까요? 건너뛰면 상황판만 설정할 수 있어요."),
                tr("Chat needs a compatible OMP. We can download a verified copy (331 MB) without replacing your programs.", "채팅하려면 호환되는 OMP가 필요해요. 기존 프로그램은 그대로 두고 안전성을 확인한 OMP(331 MB)를 받을 수 있어요."),
                Some(0),
            )
        }
    }

    fn account_prompt(&mut self, text: &str) -> win::AnyResult<()> {
        self.menu = chat_menu(text, &self.models, *KOREAN);
        let question = if self.models.is_empty() {
            tr(
                "No models found in OMP. Sign in, enter a model, or decide later.",
                "OMP에서 모델을 찾지 못했어요. 로그인하거나 직접 입력하세요. 나중에 해도 돼요.",
            )
        } else {
            tr(
                "Which account should answer? API accounts can cost extra.",
                "어떤 계정으로 답할까요? API 계정은 별도 요금이 나올 수 있어요.",
            )
        };
        let select = self
            .menu
            .first()
            .and_then(|(_, value)| (!value.starts_with("provider:")).then_some(0));
        self.choice(
            question,
            tr("Choose a subscription or account already connected to OMP. Cataly saves the model name, not your login.", "OMP에 연결한 구독이나 계정을 그대로 쓸 수 있어요. Cataly는 로그인 정보를 복사하지 않고 모델 이름만 저장해요."),
            select,
        )
    }

    fn model_prompt(&mut self, text: &str) -> win::AnyResult<()> {
        let select = (self.models.len() == 1).then_some(0);
        self.menu = self
            .models
            .drain(..)
            .map(|model| (model.clone(), model))
            .collect();
        if text.contains("N/P:") {
            self.menu.extend(options(&[
                ("Next page", "다음 페이지", "n"),
                ("Previous page", "이전 페이지", "p"),
            ]));
        }
        self.choice(
            tr(
                "Which model would you like to use?",
                "어떤 모델을 사용할까요?",
            ),
            tr(
                "Choose the AI that will reply in Discord. Only models listed by OMP are shown.",
                "Discord에서 대답할 AI를 골라 주세요. OMP에서 찾은 모델만 보여 드려요.",
            ),
            select,
        )
    }

    fn voice_prompt(&mut self, join: bool) -> win::AnyResult<()> {
        if join {
            self.menu = options(&[
                (
                    "Keep current setting (manual if new)",
                    "그대로 두기 (처음이면 수동)",
                    "",
                ),
                (
                    "Automatically join me for conversation",
                    "자동으로 통화 시작",
                    "on",
                ),
                (
                    "Manual only: /voice start",
                    "직접 시작: /voice start",
                    "off",
                ),
            ]);
            self.choice(
                tr(
                    "Join when you are alone?",
                    "혼자 있을 때 자동으로 통화할까요?",
                ),
                tr(
                    "Calls use your Codex subscription quota.",
                    "통화하면 Codex 구독 사용량을 써요.",
                ),
                Some(0),
            )
        } else {
            self.menu = options(&[
                (
                    "Keep current setting (off if new)",
                    "그대로 두기 (처음이면 음성 끄기)",
                    "",
                ),
                ("Codex subscription", "Codex 구독", "Codex"),
                ("OpenAI API", "OpenAI API", "OpenAI"),
                ("Gemini API", "Gemini API", "Gemini"),
                ("Off", "음성 끄기", "Off"),
            ]);
            self.choice(
                tr(
                    "Codex requires a separate login. API calls are billed separately.",
                    "Codex는 별도 로그인이 필요해요. API 통화는 별도 요금이 나와요.",
                ),
                tr(
                    "Voice is optional. For text chat only, leave this as it is.",
                    "음성 통화도 쓸까요? 글로만 대화하려면 처음 선택된 그대로 ‘다음’을 누르세요.",
                ),
                Some(0),
            )
        }
    }

    fn start_prompt(&mut self, text: &str) -> win::AnyResult<()> {
        self.append_log(text);
        self.menu = options(&[
            ("Start chat now", "지금 채팅 시작", "start"),
            ("Leave chat off", "채팅을 켜지 않기", "skip"),
        ]);
        self.choice(
            tr("Start chat now?", "지금 채팅을 시작할까요?"),
            tr("The hub is running but chat is off. Starting it can process waiting messages and use your account.", "Cataly는 실행 중이지만 채팅은 꺼져 있어요. 켜면 기다리던 메시지를 처리하면서 계정 사용량을 쓸 수 있어요."),
            None,
        )
    }

    fn prompt(&mut self, secret: bool, text: &str) -> win::AnyResult<()> {
        let text = visible(text);
        let mut hint = None;
        let (stage, question) = match (secret, text.as_str()) {
            (true, "Bot token (not shown):" | "Paste your Discord bot token:") => (
                Stage::SecretPrompt,
                tr(
                    "Paste the bot token below. Keep it secret. Resetting it stops any bot using the old token.",
                    "복사한 봇 토큰을 아래에 붙여 넣으세요. 남에게 알려주지 마세요. 재발급하면 이전 토큰은 더 이상 작동하지 않아요.",
                ),
            ),
            (true, text) => (Stage::SecretPrompt, text),
            (false, text)
                if text.starts_with("Install OMP?")
                    || text.starts_with("Repair OMP?")
                    || text.starts_with("Use local OMP?") =>
            {
                return self.omp_prompt(text);
            }
            (false, text) if text.starts_with("OMP chat:") || text.starts_with("Current chat:") => {
                return self.account_prompt(text);
            }
            (false, text) if text.starts_with("Chat model:") && !self.models.is_empty() => {
                return self.model_prompt(text);
            }
            (false, text) if text.starts_with("Start chat?") => return self.start_prompt(text),
            (false, text)
                if text.starts_with("Chat sign-in:") || text.starts_with("Other chat models:") =>
            {
                self.menu = options(&[
                    ("Sign in with ChatGPT", "ChatGPT 로그인", "login"),
                    ("Continue without signing in", "로그인 없이 계속", "skip"),
                ]);
                return self.choice(
                    text,
                    text,
                    Some(u32::from(text.starts_with("Other chat models:"))),
                );
            }
            (false, text) if text.starts_with("Codex sign-in:") => (Stage::Acknowledge, text),
            (false, text) if text.starts_with("Codex CLI required:") => {
                (Stage::CodexRequired, text)
            }
            (false, text) if text.starts_with("Discord voice:") => return self.voice_prompt(false),
            (false, text) if text.starts_with("Codex auto-join:") => {
                return self.voice_prompt(true);
            }
            (false, "Apply these changes? [Y/n]") => (
                Stage::Apply,
                tr(
                    "Save these settings and start Cataly?",
                    "이대로 저장하고 시작할까요?",
                ),
            ),
            (
                false,
                "Press Enter once it is on:"
                | "Select Continue after saving the change in Discord.",
            ) => {
                hint = Some(tr(
                    "In the Discord portal, go to Bot → Privileged Gateway Intents.",
                    "Discord 앱에서 Bot → Privileged Gateway Intents로 이동하세요.",
                ));
                (
                    Stage::Acknowledge,
                    tr(
                        "Turn on Message Content Intent, click Save Changes, then Continue.",
                        "Message Content Intent를 켜고 Save Changes를 누른 뒤 ‘다음’을 누르세요.",
                    ),
                )
            }
            (false, text) if text.starts_with("Enter a chat model") => (
                Stage::PlainPrompt,
                tr(
                    "Enter the full OMP model name (provider/id). Leave blank to skip.",
                    "OMP에 표시된 모델 이름을 제공자/모델 형식으로 입력하세요. 비워 두면 건너뛰어요.",
                ),
            ),
            (false, text) if text.starts_with("Which one is yours?") => (
                Stage::PlainPrompt,
                tr(text, "위 목록에서 내 Discord 서버의 번호를 입력하세요."),
            ),
            (false, text) => (Stage::PlainPrompt, text),
        };
        self.display_prompt(stage, question, hint)
    }

    fn display_prompt(
        &mut self,
        stage: Stage,
        question: &str,
        hint: Option<&str>,
    ) -> win::AnyResult<()> {
        let secret = stage == Stage::SecretPrompt;
        self.question.hwnd().SetWindowText(question)?;
        let voice_key = secret && question.contains("voice API key");
        if voice_key || matches!(stage, Stage::Choice | Stage::CodexRequired) {
            self.guide = None;
        }
        self.screen(stage)?;
        if let Some(hint) = hint {
            self.status.hwnd().SetWindowText(hint)?;
        }
        if question.starts_with("Codex sign-in:") {
            self.action
                .hwnd()
                .SetWindowText(tr("&Sign in with ChatGPT", "ChatGPT 로그인"))?;
        }
        if voice_key {
            self.status.hwnd().SetWindowText(
                tr("Use the voice provider's API key, not your Discord bot token. Calls are billed to this key.", "Discord 봇 토큰이 아니라 음성 서비스의 API 키를 입력하세요. 이 키로 통화 요금이 청구돼요."),
            )?;
        }
        match stage {
            Stage::Choice => {
                self.choices.hwnd().SetFocus();
            }
            Stage::PlainPrompt | Stage::SecretPrompt => {
                let edit = if secret { &self.secret } else { &self.plain };
                edit.set_text("")?;
                edit.hwnd().SetFocus();
            }
            _ => {
                self.action.hwnd().SetFocus();
            }
        }
        Ok(())
    }

    fn append_log(&mut self, text: &str) {
        for line in text.split('\n') {
            self.log.push_str(&visible(line));
            self.log.push_str("\r\n");
        }
        if self.log.len() > LOG_LIMIT {
            let cut = self.log.ceil_char_boundary(self.log.len() - LOG_LIMIT);
            self.log.drain(..cut);
        }
    }

    fn redraw_log(&self) -> win::AnyResult<()> {
        self.activity.set_text(&self.log)?;
        self.activity.set_selection(i32::MAX, i32::MAX);
        Ok(())
    }

    fn complete_connect(&mut self, result: Result<(), String>) -> win::AnyResult<()> {
        self.session = None;
        self.plain.set_text("")?;
        self.secret.set_text("")?;
        let stage = if let Some(fault) = self.fault.take() {
            self.append_log(fault);
            Stage::ConnectFailed
        } else if let Some(Completion::Unconfirmed(reason)) = &self.completion {
            let reason = reason.clone();
            self.append_log(&reason);
            Stage::Unconfirmed
        } else {
            match result {
                Ok(()) if matches!(self.completion, Some(Completion::Panel(_))) => Stage::Finish,
                Ok(()) => {
                    self.append_log("Cataly stopped without confirming the Discord panel. Retry setup to confirm it.");
                    Stage::ConnectFailed
                }
                Err(error) => {
                    self.append_log(&error);
                    Stage::ConnectFailed
                }
            }
        };
        if stage == Stage::Finish {
            self.log.clear();
            let notice = std::mem::take(&mut self.notice);
            self.append_log(&notice);
            self.notice = notice;
        }
        self.redraw_log()?;
        self.screen(stage)?;
        self.action.hwnd().SetFocus();
        Ok(())
    }

    fn tick(&mut self) -> win::AnyResult<bool> {
        if self.installer.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(worker) = self.installer.take()
        {
            return self.complete_install(
                worker
                    .join()
                    .unwrap_or_else(|_| Err("The signed installer stopped unexpectedly.".into())),
            );
        }
        let mut changed = false;
        for _ in 0..64 {
            let Some(session) = &self.session else { break };
            match session.receive() {
                Ok(Event::End(result)) => {
                    if self.stage == Stage::Stopping {
                        self.session = None;
                        return Ok(true);
                    }
                    self.complete_connect(result)?;
                    return Ok(false);
                }
                Err(TryRecvError::Disconnected) => {
                    if self.stage == Stage::Stopping {
                        self.session = None;
                        return Ok(true);
                    }
                    self.complete_connect(Err(
                        "Discord setup stopped unexpectedly. Please retry.".into(),
                    ))?;
                    return Ok(false);
                }
                Err(TryRecvError::Empty) => break,
                // While stopping, drain the channel without displaying new prompts.
                _ if self.stage == Stage::Stopping => {}
                Ok(Event::Log(text)) => {
                    self.append_log(&text);
                    changed = true;
                }
                Ok(_) if self.fault.is_some() => {}
                Ok(Event::Model(model))
                    if self.stage == Stage::Connecting && self.completion.is_none() =>
                {
                    self.models.push(model);
                }
                Ok(Event::Prompt { secret, text })
                    if self.stage == Stage::Connecting && self.completion.is_none() =>
                {
                    self.prompt(secret, &text)?;
                    changed = true;
                }
                Ok(Event::Guide(guide)) => {
                    if matches!(guide, Guide::Invite(_)) {
                        self.status.hwnd().SetWindowText(tr("Click Invite bot, choose your Discord server and select Authorize. Setup continues automatically.", "‘내 서버에 봇 초대’를 눌러 서버를 고르고 승인하세요. 연결되면 자동으로 넘어가요."))?;
                    }
                    self.guide = Some(guide);
                    self.update_link()?;
                }
                Ok(Event::Notice(notice))
                    if self.stage == Stage::Connecting && self.completion.is_none() =>
                {
                    self.append_log(&notice);
                    if self.notice.len() < LOG_LIMIT {
                        if !self.notice.is_empty() {
                            self.notice.push('\n');
                        }
                        self.notice.push_str(&notice);
                    }
                    changed = true;
                }
                Ok(Event::Completion(completion))
                    if self.stage == Stage::Connecting && self.completion.is_none() =>
                {
                    self.completion = Some(completion);
                }
                Ok(Event::Fault(fault)) => {
                    self.stop_for_fault(fault)?;
                }
                Ok(
                    Event::Model(_)
                    | Event::Prompt { .. }
                    | Event::Notice(_)
                    | Event::Completion(_),
                ) => {
                    self.stop_for_fault(
                        "Cataly sent setup steps out of order. Close Setup and try the installer again.",
                    )?;
                }
            }
        }
        if changed {
            self.redraw_log()?;
        }
        Ok(false)
    }

    fn stop_for_fault(&mut self, fault: &'static str) -> win::AnyResult<()> {
        self.fault = Some(fault);
        if let Some(session) = &self.session {
            session.stop();
        }
        self.plain.set_text("")?;
        self.secret.set_text("")?;
        self.screen(Stage::Connecting)
    }

    fn request_close(&mut self) -> win::AnyResult<bool> {
        if self.stage == Stage::Installing
            || self.stage == Stage::Stopping && self.session.is_some()
        {
            return Ok(false);
        }
        if let Some(session) = &self.session {
            session.stop();
            self.secret.set_text("")?;
            self.plain.set_text("")?;
            self.screen(Stage::Stopping)?;
            return Ok(false);
        }
        Ok(true)
    }
}

fn visible(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\t')
        .collect()
}

fn show(control: &win::HWND, visible: bool) {
    control.ShowWindow(if visible {
        co::SW::SHOWNA
    } else {
        co::SW::HIDE
    });
}

fn label(window: &gui::WindowMain, text: &str, y: i32, height: i32, visible: bool) -> gui::Label {
    gui::Label::new(
        window,
        gui::LabelOpts {
            text,
            position: gui::dpi(24, y),
            size: gui::dpi(WIDTH - 48, height),
            window_style: if visible {
                HIDDEN | co::WS::VISIBLE
            } else {
                HIDDEN
            },
            ..Default::default()
        },
    )
}

fn button(
    window: &gui::WindowMain,
    text: &str,
    x: i32,
    y: i32,
    width: i32,
    visible: bool,
) -> gui::Button {
    let style = HIDDEN | co::WS::TABSTOP;
    gui::Button::new(
        window,
        gui::ButtonOpts {
            text,
            position: gui::dpi(x, y),
            width: gui::dpi_x(width),
            height: gui::dpi_y(32),
            window_style: if visible {
                style | co::WS::VISIBLE
            } else {
                style
            },
            ..Default::default()
        },
    )
}

fn edit(window: &gui::WindowMain, control_style: co::ES) -> gui::Edit {
    gui::Edit::new(
        window,
        gui::EditOpts {
            position: gui::dpi(24, 395),
            width: gui::dpi_x(WIDTH - 48),
            control_style,
            window_style: HIDDEN | co::WS::TABSTOP,
            ..Default::default()
        },
    )
}

fn open_link(window: &gui::WindowMain, url: &str) {
    let opened = win::CoInitializeEx(co::COINIT::APARTMENTTHREADED | co::COINIT::DISABLE_OLE1DDE)
        .map_err(|err| err.to_string())
        .and_then(|_apartment| {
            window
                .hwnd()
                .ShellExecute("open", url, None, None, co::SW::SHOWNORMAL)
                .map_err(|err| err.to_string())
        });
    if let Err(err) = opened {
        let _ = window.hwnd().MessageBox(
            &format!("Could not open your web browser: {err}\n\nCopy this address into your browser:\n{url}"),
            TITLE,
            co::MB::ICONWARNING,
        );
    }
}

fn brand(window: &gui::WindowMain) {
    let _icon = gui::Label::new(
        window,
        gui::LabelOpts {
            text: "#101",
            position: gui::dpi(24, 21),
            size: gui::dpi(36, 36),
            control_style: co::SS::ICON | co::SS::CENTERIMAGE,
            ..Default::default()
        },
    );
    let _divider = gui::Label::new(
        window,
        gui::LabelOpts {
            text: "",
            position: gui::dpi(24, 65),
            size: gui::dpi(WIDTH - 48, 2),
            control_style: co::SS::ETCHEDHORZ,
            ..Default::default()
        },
    );
    window.on().wm(co::WM::PAINT, {
        let window = window.clone();
        move |_| paint_title(window.hwnd())
    });
}

fn paint_title(window: &win::HWND) -> win::AnyResult<isize> {
    let paint = window.BeginPaint()?;
    let mut font = win::LOGFONT::new_face(-gui::dpi_y(26), "Segoe UI");
    font.lfWeight = co::FW::SEMIBOLD;
    let font = win::HFONT::CreateFontIndirect(&font)?;
    let _selected = paint.SelectObject(&*font)?;
    paint.SetBkMode(co::BKMODE::TRANSPARENT)?;
    paint.SetTextColor(win::GetSysColor(co::COLOR::BTNTEXT))?;
    let mut bounds = win::RECT {
        left: gui::dpi_x(76),
        top: gui::dpi_y(15),
        right: gui::dpi_x(WIDTH - 24),
        bottom: gui::dpi_y(56),
    };
    paint.DrawText(TITLE, &mut bounds, co::DT::SINGLELINE | co::DT::VCENTER)?;
    Ok(0)
}

pub(super) fn run() -> win::AnyResult<Option<Installation>> {
    let window = gui::WindowMain::new(gui::WindowMainOpts {
        title: TITLE,
        size: gui::dpi(WIDTH, HEIGHT),
        class_icon: gui::Icon::Id(101),
        ..Default::default()
    });
    let wizard = Wizard::new(&window);
    let (action, close, link, update) = (
        wizard.action.clone(),
        wizard.close.clone(),
        wizard.link.clone(),
        wizard.update.clone(),
    );
    let wizard = Rc::new(RefCell::new(wizard));
    action.on().bn_clicked({
        let wizard = wizard.clone();
        let window = window.clone();
        move || {
            if wizard.borrow_mut().action()? {
                window.close();
            }
            Ok(())
        }
    });
    close.on().bn_clicked({
        let window = window.clone();
        move || {
            window.close();
            Ok(())
        }
    });
    link.on().bn_clicked({
        let wizard = wizard.clone();
        let window = window.clone();
        move || {
            let url = wizard.borrow().link_url().map(str::to_owned);
            if let Some(url) = url {
                open_link(&window, &url);
            }
            Ok(())
        }
    });
    update.on().bn_clicked({
        let wizard = wizard.clone();
        move || {
            let mut wizard = wizard.borrow_mut();
            if wizard.stage == Stage::CodexRequired {
                wizard.send_answer("skip".into())?;
            } else if wizard.stage.can_connect() {
                wizard.begin_install()?;
            }
            Ok(())
        }
    });
    window.on().wm_create({
        let wizard = wizard.clone();
        let window = window.clone();
        move |_| {
            wizard.borrow_mut().initialize()?;
            window.hwnd().SetTimer(TIMER, 100, None)?;
            Ok(0)
        }
    });
    window.on().wm_timer(TIMER, {
        let wizard = wizard.clone();
        let window = window.clone();
        move || {
            if wizard.borrow_mut().tick()? {
                window.close();
            }
            Ok(())
        }
    });
    window.on().wm(co::WM::CLOSE, {
        let wizard = wizard.clone();
        let window = window.clone();
        move |_| {
            if wizard.borrow_mut().request_close()? {
                window.hwnd().DestroyWindow()?;
            }
            Ok(0)
        }
    });
    let result = window.run_main(None);
    let mut wizard = wizard.borrow_mut();
    if let Some(worker) = wizard.installer.take() {
        // Do not return partway through the signed install on a window error.
        let _ = worker.join();
    }
    if let Some(session) = wizard.session.take() {
        session.stop_and_wait();
    }
    result?;
    Ok(wizard.installed.take())
}
