# UI kit

[`crates/ui-kit`](../crates/ui-kit) is the pieces every page is built from. It knows nothing of
games, so any part and any game can use it.

| Piece | What it's for |
|---|---|
| `alert`, `error_note`, `error_text`, `failure` | How a failure reads. A refusal is shown as the server worded it |
| `Confirm` | A button that asks before it acts |
| `Switch` | Something that's on or off |
| `SideDrawer` | A drawer that pulls out from the side of the screen |
| `Photo` | A photo that fills the screen when it's tapped. It can show a smaller copy until then |
| `Edit`, `SaveButton`, `Unsaved` | A form that knows what in it hasn't been saved |
| `hydrated`, `ClientOnly` | For what only the browser can show |
| `plural` | "1 catch", "3 catches" |

## Styles

[`style/kit.css`](../crates/ui-kit/style/kit.css) has the page layouts, panels, buttons, badges, form
fields and dialogs. Each part has a `style` folder too, for what only it draws. A game imports the
parts it uses into one file, which Tailwind builds:

```css
@import "tailwindcss";
@import "../crates/card-studio/style/cards.css";
@import "../crates/proof/style/proof.css";
@import "../crates/flow/style/flow.css";
@import "./assassin.css";
@import "../crates/map/style/map.css";
@import "../crates/ui-kit/style/kit.css";
```

Keep that order. Some rules in one file refine a class from another, and between two that are equally
specific the later one wins.

Tailwind only looks for utility classes in the folder it runs in. For GPS Tag that's the whole repo. A
game in a folder of its own has to name the parts' folder too, or their pages lose half their layout:

```css
@source "../../../crates";
```

## Features

It has two features, as every part does: `ssr` for the server and `hydrate` for the browser.
