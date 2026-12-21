//! Built-in skills embedded at compile time.
//!
//! `CARGO_MANIFEST_DIR` points at the build machine, not the installed app, so a
//! path-based builtin directory disappears on a clean desktop install. These
//! `include_str!` entries travel inside the binary and are therefore available
//! everywhere: desktop bundles, `haru-server`, and the CLI.
//!
//! Every markdown file under `apps/desktop/src-tauri/resources/skills` must be listed here;
//! `loader::tests::every_bundled_skill_file_is_embedded` fails the build if a
//! newly added skill is missed.

/// One built-in skill file. `rel_path` uses `/` separators and is relative to
/// `apps/desktop/src-tauri/resources/skills`.
pub struct EmbeddedSkill {
    pub rel_path: &'static str,
    pub raw: &'static str,
}

pub static BUILTIN_SKILLS: &[EmbeddedSkill] = &[
    EmbeddedSkill {
        rel_path: "accessibility.md",
        raw: include_str!("../../../resources/skills/accessibility.md"),
    },
    EmbeddedSkill {
        rel_path: "browser-check.md",
        raw: include_str!("../../../resources/skills/browser-check.md"),
    },
    EmbeddedSkill {
        rel_path: "bug-hunter/SKILL.md",
        raw: include_str!("../../../resources/skills/bug-hunter/SKILL.md"),
    },
    EmbeddedSkill {
        rel_path: "code-review.md",
        raw: include_str!("../../../resources/skills/code-review.md"),
    },
    EmbeddedSkill {
        rel_path: "debugging.md",
        raw: include_str!("../../../resources/skills/debugging.md"),
    },
    EmbeddedSkill {
        rel_path: "design-system.md",
        raw: include_str!("../../../resources/skills/design-system.md"),
    },
    EmbeddedSkill {
        rel_path: "git-workflow.md",
        raw: include_str!("../../../resources/skills/git-workflow.md"),
    },
    EmbeddedSkill {
        rel_path: "landing-page.md",
        raw: include_str!("../../../resources/skills/landing-page.md"),
    },
    EmbeddedSkill {
        rel_path: "memory-steward.md",
        raw: include_str!("../../../resources/skills/memory-steward.md"),
    },
    EmbeddedSkill {
        rel_path: "one-shot-build.md",
        raw: include_str!("../../../resources/skills/one-shot-build.md"),
    },
    EmbeddedSkill {
        rel_path: "pr-review/SKILL.md",
        raw: include_str!("../../../resources/skills/pr-review/SKILL.md"),
    },
    EmbeddedSkill {
        rel_path: "project-scaffold.md",
        raw: include_str!("../../../resources/skills/project-scaffold.md"),
    },
    EmbeddedSkill {
        rel_path: "refactoring.md",
        raw: include_str!("../../../resources/skills/refactoring.md"),
    },
    EmbeddedSkill {
        rel_path: "responsive-layout.md",
        raw: include_str!("../../../resources/skills/responsive-layout.md"),
    },
    EmbeddedSkill {
        rel_path: "subagent-orchestration.md",
        raw: include_str!("../../../resources/skills/subagent-orchestration.md"),
    },
    EmbeddedSkill {
        rel_path: "testing-strategy.md",
        raw: include_str!("../../../resources/skills/testing-strategy.md"),
    },
    EmbeddedSkill {
        rel_path: "web-framework-choice.md",
        raw: include_str!("../../../resources/skills/web-framework-choice.md"),
    },
    EmbeddedSkill {
        rel_path: "web-performance.md",
        raw: include_str!("../../../resources/skills/web-performance.md"),
    },
];
