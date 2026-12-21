---
name: web-framework-choice
description: Use when starting a new web project or when deciding between Vite and Next.js. Activates whenever the project has no framework yet, or the user asks which framework to pick.
user-invocable: true
---

# web-framework-choice

Picks the right web framework for the job, and stops framework drift before it starts.

1. Default to Vite (vanilla or React) for websites that are mostly static and do not require SSR, CSR-hydration, SEO crawling, or server API routes.
2. Use Next.js ONLY when the site genuinely needs SSR/ISR, route-level SEO, or server-side API routes — or when the user explicitly requests it.
3. When in doubt, choose Vite. Do not pick Next.js because it is more popular or familiar.
4. Consider whether the site needs server-side code at all. A static export or client-side app is almost always simpler to host and maintain.
5. Ask only when the requirement is genuinely ambiguous; otherwise decide and move on.
6. Never switch frameworks mid-build. Once scaffolding starts, the choice is locked unless the user explicitly overrides.

## What this skill does not do

This skill does not set up the project (see project-scaffold), does not write any code, and does not make SEO or SSR decisions on the user's behalf without their request. It is not a general-purpose architecture review.
