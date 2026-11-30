use crate::phase::{Phase, Task};
use std::{collections::VecDeque, fmt::Write};

pub(crate) struct Schedule {
    pub levels: Vec<usize>,
    pub waves: Vec<Vec<usize>>,
}

impl Schedule {
    // Phase reader rejects cycles and unknown dependencies before scheduling.
    pub(crate) fn new(tasks: &[Task]) -> Self {
        let mut waiting = vec![0; tasks.len()];
        let mut dependents = vec![Vec::new(); tasks.len()];
        let mut ready = VecDeque::new();
        for (index, task) in tasks.iter().enumerate() {
            waiting[index] = task.deps.len();
            if task.deps.is_empty() {
                ready.push_back(index);
            }
            for &dependency in &task.deps {
                dependents[dependency].push(index);
            }
        }
        let mut levels = vec![0; tasks.len()];
        while let Some(index) = ready.pop_front() {
            for &dependent in &dependents[index] {
                levels[dependent] = levels[dependent].max(levels[index] + 1);
                waiting[dependent] -= 1;
                if waiting[dependent] == 0 {
                    ready.push_back(dependent);
                }
            }
        }
        let mut waves = vec![Vec::new(); levels.iter().max().map_or(0, |level| level + 1)];
        for (index, &level) in levels.iter().enumerate() {
            waves[level].push(index);
        }
        Self { levels, waves }
    }

    pub(crate) fn critical_path<'a>(&self, tasks: &'a [Task]) -> Vec<&'a str> {
        let Some(&end) = self.waves.last().and_then(|wave| wave.first()) else {
            return Vec::new();
        };
        let mut index = end;
        let mut path = Vec::new();
        loop {
            let task = &tasks[index];
            path.push(task.id.as_str());
            // JS chooses the first deepest prerequisite, not the last.
            let Some(&next) = task.deps.iter().rev().max_by_key(|&&dep| self.levels[dep]) else {
                break;
            };
            index = next;
        }
        path.reverse();
        path
    }
}

pub(crate) fn status(names: &[String], phases: &[Phase]) -> String {
    let mut current = None;
    let mut output = String::new();
    for (name, phase) in names.iter().zip(phases) {
        let total = phase.tasks.len();
        let done = with_status(&phase.tasks, "completed").count();
        if done != total && current.is_none() {
            current = Some(name.as_str());
        }
        write!(output, "{name} {}: {done}/{total} done", phase.title).unwrap();
        for status in ["in_progress", "fail"] {
            let ids = with_status(&phase.tasks, status).collect::<Vec<_>>();
            if !ids.is_empty() {
                write!(output, " | {status}: {}", ids.join(", ")).unwrap();
            }
        }
        output.push('\n');
    }
    writeln!(
        output,
        "Current: {}",
        current.unwrap_or("none (plan complete)")
    )
    .unwrap();
    output
}

fn with_status<'a>(tasks: &'a [Task], status: &'a str) -> impl Iterator<Item = &'a str> {
    tasks
        .iter()
        .filter(move |task| task.status == status)
        .map(|task| task.id.as_str())
}

pub(crate) fn waves(names: &[String], phases: &[Phase]) -> String {
    let (mut total_waves, mut total_tasks, mut peak) = (0, 0, 0);
    let mut output = String::new();
    for (name, phase) in names.iter().zip(phases) {
        let schedule = Schedule::new(&phase.tasks);
        total_waves += schedule.waves.len();
        total_tasks += phase.tasks.len();
        writeln!(output, "## {name} - {}", phase.title).unwrap();
        if schedule.waves.is_empty() {
            output.push_str("No tasks.\n");
        }
        for (index, wave) in schedule.waves.iter().enumerate() {
            peak = peak.max(wave.len());
            let labels = wave
                .iter()
                .map(|&i| {
                    let task = &phase.tasks[i];
                    let mut label = task.id.clone();
                    if let Some(agent) = &task.agent {
                        write!(label, " [{agent}]").unwrap();
                    }
                    if task.status != "todo" {
                        write!(label, " ({})", task.status).unwrap();
                    }
                    label
                })
                .collect::<Vec<_>>();
            writeln!(
                output,
                "Wave {} ({}): {}",
                index + 1,
                wave.len(),
                labels.join(", ")
            )
            .unwrap();
        }
        let path = schedule.critical_path(&phase.tasks);
        writeln!(
            output,
            "Critical path ({}): {}\n",
            path.len(),
            if path.is_empty() {
                "-".into()
            } else {
                path.join(" -> ")
            }
        )
        .unwrap();
    }
    let avg = if total_waves == 0 {
        "0".into()
    } else {
        let ratio = total_tasks as f64 / total_waves as f64;
        // Exact .xx5 ties representable as f64 have odd eighths. JS toFixed rounds these up.
        if (ratio * 8.0) % 2.0 == 1.0 {
            format!("{:.2}", (ratio * 100.0).ceil() / 100.0)
        } else {
            format!("{ratio:.2}")
        }
    };
    writeln!(output, "Summary: {} phases (sync barriers), {total_waves} sequential waves, {total_tasks} tasks, peak width {peak}, avg parallelism {avg}", phases.len()).unwrap();
    output
}
