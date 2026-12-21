---
name: project-scaffold
description: Use when creating a brand-new project from scratch, initializing git, or setting up CI. Activates when scaffolding, npm create, repo init, or GitHub Actions setup is requested.
user-invocable: true
---

# project-scaffold

Creates clean, reproducible project skeletons with version control and CI from the start.

1. Use `npm create vite@latest` for Vite projects; use create-next-app only when web-framework-choice calls for Next.js.
2. Choose the minimal template that matches the goal — no UI framework when vanilla suffices.
3. Initialize git in the project root before writing custom code.
4. Create a .gitignore covering node_modules, dist, build, .env, and OS clutter.
5. Create .env.example with every environment variable the project reads, and never commit real secrets.
6. Add a CI skeleton (GitHub Actions) that installs, lints, type-checks, and builds on push and PR.
7. Add the standard scripts (dev, build, preview, lint, test) to package.json.
8. Run the scaffolded dev server and build once to confirm the skeleton compiles before adding features.

## What this skill does not do

This skill does not choose the framework (see web-framework-choice), does not set up the design system (see design-system), and does not build the actual features of the app.
