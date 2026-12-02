use crate::backend::events::Event;
use crate::game_scenes::base::SceneSwitch;
use crate::game_scenes::home_terminal::commands::compile_command::compile_cmd;
use crate::game_state::{with_game_state, with_game_state_mut};
use crate::widgets::terminal::{ChainCmd, ParagraphCmd, RunningCommand};
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::text::Text;
use ratatui_core::widgets::StatefulWidget;
use ratatui_widgets::paragraph::Paragraph;
use std::cell::RefCell;
use std::time::Duration;

pub(super) fn run_cmd() -> Box<dyn RunningCommand<SceneSwitch>> {
    if with_game_state(|game_state| {
        (game_state.compiled_program.is_none() || game_state.is_stale)
            && game_state.upgrades.auto_compile.value()
    }) {
        Box::new(ChainCmd::new(
            compile_cmd(),
            Box::new(|_| run_cmd_without_auto_compile()),
            true,
        ))
    } else {
        run_cmd_without_auto_compile()
    }
}

fn run_cmd_without_auto_compile() -> Box<dyn RunningCommand<SceneSwitch>> {
    let is_stale =
        with_game_state(|game_state| game_state.compiled_program.is_some() && game_state.is_stale);
    if is_stale {
        Box::new(ChainCmd::new(
            Box::new(ParagraphCmd::new(Paragraph::new(Text::from(
                "Warning: code has changed since last compile; running the old compiled version.",
            )))),
            Box::new(|_| run_cmd_inner()),
            true,
        ))
    } else {
        run_cmd_inner()
    }
}

fn run_cmd_inner() -> Box<dyn RunningCommand<SceneSwitch>> {
    let program_stats = with_game_state_mut(|game_state| game_state.get_or_compute_program_stats());
    if let Some((resource_gain, execution_time)) = program_stats {
        // Successful run
        Box::new(ChainCmd::new(
            Box::new(RunCmd::new(execution_time)),
            Box::new(move |run_cmd: &RunCmd| {
                if run_cmd.was_cancelled() {
                    return Box::new(ParagraphCmd::new(Paragraph::new(Text::from(
                        "Run cancelled.",
                    ))));
                }
                with_game_state_mut(|game_state| {
                    game_state.current_resources += resource_gain.clone();
                    let mut text = format!("Gained {}", resource_gain.fmt_oneline());
                    if let Some(Ok(program)) = &game_state.compiled_program {
                        let instructions: u64 = program.instruction_counts.iter().flatten().sum();
                        text += &format!("\nInstructions executed: {instructions:e}");
                        if game_state.upgrades.unlock_sleep.value() {
                            let sleep_sum: f64 = program.sleep_calls.iter().sum();
                            text += &format!("\nTotal sleep: {sleep_sum:e}s");
                        }
                        if game_state.upgrades.unlock_print.value() {
                            text += &format!(
                                "\nLongest print: {:e} chars",
                                program.print_len.unwrap_or(0.)
                            );
                        }
                        if game_state.upgrades.unlock_brk.value() {
                            // The instruction counts are split once per brk call.
                            let brk_count = program.instruction_counts.len().saturating_sub(1);
                            text += &format!("\nBreakpoints hit: {brk_count}");
                        }
                    }
                    let text = Text::from(text);
                    Box::new(ParagraphCmd::new(Paragraph::new(text)))
                })
            }),
            false,
        ))
    } else {
        let compiled_program = with_game_state(|game_state| game_state.compiled_program.clone());
        if let Some(Err((err, exec_duration))) = compiled_program {
            // Display error
            Box::new(ChainCmd::new(
                Box::new(RunCmd::new(exec_duration)),
                Box::new(move |_| Box::new(ParagraphCmd::new(Paragraph::new(Text::from(err))))),
                false,
            ))
        } else {
            // Not compiled yet
            Box::new(ParagraphCmd::new(Paragraph::new(Text::from(
                "The current code has not been compiled yet.",
            ))))
        }
    }
}

struct RunCmd {
    // when waiting
    active_duration: Duration,
    completion_duration: Duration,
    throbber_state: RefCell<throbber_widgets_tui::ThrobberState>,
    // after waiting
    result: Option<Result<(), String>>,
}

impl RunCmd {
    const THROBBER_STEP_SPEED: Duration = Duration::from_millis(300);
    const THROBBER_SET: throbber_widgets_tui::Set = throbber_widgets_tui::BRAILLE_SIX;

    fn new(duration: Duration) -> Self {
        let mut throbber_state = RefCell::new(throbber_widgets_tui::ThrobberState::default());
        throbber_state
            .get_mut()
            .calc_step(rand::random_range(0..Self::THROBBER_SET.symbols.len()) as i8);
        RunCmd {
            active_duration: Duration::from_millis(0),
            completion_duration: duration,
            throbber_state,
            result: None,
        }
    }

    fn was_cancelled(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

impl RunningCommand<SceneSwitch> for RunCmd {
    fn is_done(&self) -> bool {
        self.result.is_some()
    }

    fn update(&mut self, _events: &[Event], time_delta: Duration) {
        if self.completion_duration <= self.active_duration {
            if self.result.is_none() {
                self.result = Some(Ok(()));
            }
        } else {
            // Animate loading
            let throbber_animation_steps =
                |d: Duration| d.div_duration_f32(RunCmd::THROBBER_STEP_SPEED) as i8;
            let old_duration = self.active_duration;
            self.active_duration += time_delta;
            let throbber_animation_step_div = throbber_animation_steps(self.active_duration)
                - throbber_animation_steps(old_duration);
            if throbber_animation_step_div > 0 {
                self.throbber_state
                    .borrow_mut()
                    .calc_step(throbber_animation_step_div);
            }
        }
    }

    fn cancel(&mut self) {
        self.result = Some(Err("Cancelled by user".to_string()))
    }

    fn render(&self, area: Rect, buf: &mut Buffer) {
        let full = throbber_widgets_tui::Throbber::default()
            .style(ratatui::style::Style::default().fg(ratatui::style::Color::Cyan))
            .throbber_style(
                ratatui::style::Style::default().add_modifier(ratatui::style::Modifier::BOLD),
            )
            .throbber_set(RunCmd::THROBBER_SET)
            .use_type(throbber_widgets_tui::WhichUse::Spin);
        StatefulWidget::render(full, area, buf, &mut *self.throbber_state.borrow_mut());
    }

    fn height(&self, _columns: u16) -> u16 {
        1
    }

    fn get_metadata(&self) -> SceneSwitch {
        SceneSwitch::NoSwitch
    }
}
