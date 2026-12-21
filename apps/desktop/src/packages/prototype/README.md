# Prototype workspace

Canvas-first Prototype surface for the ADE: an infinite canvas of artboard
frames, each hosting one component from `<project>/.haru/components/<id>/`.

## Layout

- **Infinite canvas** - pan with the Hand tool, space, middle button or
  Alt+drag; wheel zooms around the cursor. Fit / zoom controls live in the
  bottom tool pill.
- **Frames** - artboard cards with a label header. Create with the Frame tool
  (`F`) by dragging, move by the header, resize from the corners, duplicate,
  delete and reorder by z from the frame menu or shortcuts.
- **Project scope** - the bottom-left button lists the window's projects and
  switches the canvas; each project has its own persisted document.
- **Tool pill** - Select (`V`), Hand (`H`), Inspect (`I`), Comment (`C`) and
  Frame (`F`), plus the zoom readout.
- **Inspect** - reuses `agent-window/right/ComponentCanvas` (`variant="embed"`)
  and the `haru:prototype-selection` event from `lib/api/componentInspector`.
- **Comments** - pins in world space with an inline note popover; persisted per
  project and attached to chat context.
- **Chat drawer** - top-right toggle opens the canonical thread
  (`useCanonicalThread`) with the shared transcript and composer. The canvas
  context rides as a `<prototype-context>` block; nothing is sent on its own.

## Persistence

One versioned blob per project in localStorage:

```
haru:prototype:canvas:v1:<projectDir>
{ version: 1, viewport, frames: [{ id, title, componentId, x, y, width, height, z }], comments }
```

Every field is validated and clamped on read. Future versions are ignored;
storage failures are silent; writes are debounced.

## Performance

- Previews mount only for frames intersecting the viewport (plus a margin),
  capped at 12, and only at zoom >= 0.35.
- Frame drag/resize writes the DOM in one rAF and commits React state on
  pointer up.
- Caps: 100 frames, 200 comments per project.
