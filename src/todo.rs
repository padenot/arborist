use console::style;
use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressStyle};

use crate::cli::TodoOnly;
use crate::model::TodoItem;

pub struct TodoProgress {
    _multi: MultiProgress,
    pub phab_queue: Option<ProgressBar>,
    pub bugzilla_queue: ProgressBar,
    pub merge_queue: ProgressBar,
    pub pipeline: ProgressBar,
}

impl TodoProgress {
    fn draw_target() -> ProgressDrawTarget {
        ProgressDrawTarget::stderr_with_hz(20)
    }

    fn queue_bar(multi: &MultiProgress, label: &str, total: u64, color: &str) -> ProgressBar {
        let pb = multi.add(ProgressBar::new(total));
        let tmpl = format!(
            "{{bar:34.{color}/black}} {{pos:>3}}/{{len:<3}} {{prefix:>14}} {{msg}}",
            color = color
        );
        pb.set_style(ProgressStyle::with_template(&tmpl).expect("valid progress template"));
        pb.set_prefix(label.to_string());
        pb.set_message("queued");
        pb
    }

    pub fn new(has_phab: bool) -> Self {
        let multi = MultiProgress::new();
        multi.set_draw_target(Self::draw_target());
        multi.set_move_cursor(true);
        let phab = if has_phab {
            Some(Self::queue_bar(&multi, "phab queue", 2, "cyan"))
        } else {
            None
        };
        let bugzilla = Self::queue_bar(&multi, "bz queue", 1, "magenta");
        let merge = Self::queue_bar(&multi, "merge queue", 4, "yellow");
        let pipeline = multi.add(ProgressBar::new(4));
        pipeline.set_style(
            ProgressStyle::with_template("{bar:40.cyan/blue} {pos}/{len} {prefix:>10} {msg}")
                .expect("valid progress template"),
        );
        pipeline.set_prefix("pipeline".to_string());
        pipeline.set_message("starting");
        Self {
            _multi: multi,
            phab_queue: phab,
            bugzilla_queue: bugzilla,
            merge_queue: merge,
            pipeline,
        }
    }
}

fn style_status(status: &str) -> console::StyledObject<&str> {
    if status.eq_ignore_ascii_case("accepted") {
        style(status).black().on_green().bold()
    } else if status.eq_ignore_ascii_case("changes planned")
        || status.eq_ignore_ascii_case("needs revision")
    {
        style(status).black().on_yellow().bold()
    } else {
        style(status).dim()
    }
}

fn style_source(source: &str) -> console::StyledObject<String> {
    match source {
        "phabricator" => style(format!("[{}]", source)).cyan().bold(),
        "bugzilla" => style(format!("[{}]", source)).magenta().bold(),
        _ => style(format!("[{}]", source)).white().bold(),
    }
}

pub fn print_todo_report(items: &[TodoItem]) {
    let needinfo = items
        .iter()
        .filter(|item| item.action == "respond to this needinfo request")
        .count();
    let review = items
        .iter()
        .filter(|item| item.action == "answer review comments")
        .count();
    let land = items
        .iter()
        .filter(|item| item.action == "land this patch")
        .count();
    let phab_count = items
        .iter()
        .filter(|item| item.source == "phabricator")
        .count();
    let bz_count = items.iter().filter(|item| item.source == "bugzilla").count();

    println!();
    println!(
        "{}",
        style("========== ARBORIST TODO NEXT ==========")
            .cyan()
            .bold()
    );
    println!(
        "{} {}   {} {}   {} {}   {} {}   {} {}",
        style("total").bold(),
        style(items.len()).white().bold(),
        style("needinfo").bold(),
        style(needinfo).magenta().bold(),
        style("review").bold(),
        style(review).yellow().bold(),
        style("land").bold(),
        style(land).green().bold(),
        style("phab/bz").bold(),
        style(format!("{phab_count}/{bz_count}")).cyan().bold()
    );
    println!(
        "{}",
        style("========================================")
            .cyan()
            .bold()
    );

    let mut current_group = String::new();
    for item in items {
        if item.action != current_group {
            current_group = item.action.clone();
            println!();
            println!(
                "{}",
                style(format!("--- {} ---", current_group.to_uppercase()))
                    .yellow()
                    .bold()
            );
        }
        println!(
            "{} {} {}",
            style_source(&item.source),
            style_status(&item.status),
            style(&item.url).underlined().blue()
        );
        println!(
            "{} {}",
            style("title").bold().white(),
            style(&item.title).bold()
        );
        if let Some(summary) = item.comment_summary.as_deref() {
            println!("{} {}", style("comment").yellow().bold(), summary);
        }
        if let Some(reply) = item.suggested_reply.as_deref() {
            println!("{} {}", style("draft").green().bold(), reply);
        }
        println!(
            "{}",
            style("----------------------------------------").dim()
        );
    }
}

pub fn action_matches_filter(action: &str, filter: &TodoOnly) -> bool {
    match filter {
        TodoOnly::All => true,
        TodoOnly::Land => action == "land this patch",
        TodoOnly::Review => action == "answer review comments",
        TodoOnly::Needinfo => action == "respond to this needinfo request",
    }
}

pub fn propose_reply(action: &str, comment_summary: Option<&str>) -> Option<String> {
    match action {
        "answer review comments" => {
            let summary = comment_summary.unwrap_or("the feedback");
            Some(format!(
                "Thanks for the review. I'll address this ({summary}) and upload an updated revision shortly."
            ))
        }
        "respond to this needinfo request" => {
            let summary = comment_summary.unwrap_or("the request");
            Some(format!(
                "Thanks for the ping. Here's the requested update regarding {summary}: <fill in concrete status/answer>."
            ))
        }
        _ => None,
    }
}
