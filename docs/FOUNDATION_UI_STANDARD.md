# Desktop Foundation UI engineering standard

This is normative guidance for developers and coding agents. Read it before
changing a UI component. “Must” describes an acceptance requirement. A component
that does not satisfy it has a migration defect; documenting the requirement does
not make the component compliant. Keep this document synchronized with code.

## Scope and precedence

See [the official Google reference index](MATERIAL_REFERENCES.md) for the full
canonical foundation/style/component link catalogue, including specifications,
guidelines and accessibility pages.

All Foundation-owned windows, widgets, lists, menus, dialogs, popups, overlays,
notifications and readouts form one UI. Supported platform: CachyOS + Niri.
CachyOS + Niri is the officially supported reference configuration; unsupported
environments are not prohibited. Prefer capability checks over distribution-name
blocks, and do not promise another supported compositor integration. Existing
legacy gates are documented in the root handbook as a migration gap.
QML owns presentation and immediate interaction; Rust owns actual system actions,
validation, persistence and backend data. Python is available where it provides a
clear engineering benefit; it should not duplicate the Rust backend.

User requirements override this standard. Material specifications govern design
where there is no explicit desktop adaptation below. Existing external application
UIs (including btop in Kitty) are integration boundaries, not QML components.

## Authoritative design references

Consult the relevant **official** page when implementing a control; retain its
link in the change description or component comment when copying measurements.
Do not label a visually similar custom control a specification-exact component.

- [Material 3](https://m3.material.io/)
- [Expressive motion and springs](https://m3.material.io/styles/motion/overview/how-it-works)
- [Motion specifications](https://m3.material.io/styles/motion/overview/specs)
- [Color roles](https://m3.material.io/styles/color/roles)
- [Typography](https://m3.material.io/styles/typography/overview)
- [Shape](https://m3.material.io/styles/shape/overview)
- [Buttons](https://m3.material.io/components/buttons/overview)
- [Sliders](https://m3.material.io/components/sliders/overview)
- [Switches](https://m3.material.io/components/switch/overview)
- [Lists](https://m3.material.io/components/lists/overview)
- [Menus](https://m3.material.io/components/menus/overview)
- [Dialogs](https://m3.material.io/components/dialogs/overview)
- [Accessibility](https://m3.material.io/foundations/accessible-design/overview)

The current Expressive motion system is spring-based, with spatial and effects
families. Legacy duration/easing tokens are not the entire current specification.
Shared `SpringValue` uses the physical Expressive presets for component shape and
position. Retained Bezier effects and bounded sidebar/popup timings are documented
desktop adaptations, not physical springs. See [motion and gallery coverage](motion.md).
Some Google pages require JavaScript: if a page cannot be inspected, say so and
verify measurements through Google's official implementation rather than guessing.

### Explicit desktop adaptations

- Logical QML pixels are the desktop counterpart of dp; let Qt/Niri handle scaling.
- No QML drop shadows or simulated elevation shadows. Tonal surfaces, spacing and
  outlines express hierarchy. The owner's Niri window-shadow experiment is
  documented in `niri-shadows.md`; layer and overview workspace shadows stay off.
  Managed Niri rounds workspace previews and feathers them into the overview
  backdrop only for confirmed fullscreen content. This compositor effect does
  not change individual component styling.
- Physical screen corners use four small, black, input-transparent cutouts
  per output. By default they use Overlay so fullscreen apps retain rounding;
  `screen_corners.cover_fullscreen=false` selects Top for native fullscreen
  scanout. This is an explicit display-edge adaptation, not a UI
  surface color or shadow. The secure lock covers either layer natively.
  The gallery uses the same `ScreenCornerMask`; see `screen-corners.md`.
- Outer QML cards/readouts and Control Center detail groups use a quiet 1px
  `primary` border at 65% opacity, with a faint tonal halo. It follows the
  wallpaper palette; selection and keyboard focus remain separate, stronger states.
- The Control Center overview uses split audio tiles and quieter tonal groups with a 12% on-surface hairline. Network and mixer navigation sit directly on the glass. The gradient preserves the configured sidebar alpha.
- Google Sans Flex is UI type; Google Sans Code is for code/tabular diagnostic text.
- Keep the graphite base with wallpaper-derived Material roles; never substitute
  an arbitrary blue or pink for a generated semantic role.
- Left control center and right monitor use existing mirrored 720px/full-height
  geometry, 12px padding, 14px inner corners and shared 50% background opacity. Their existing
  240ms/180ms reversible slide is a desktop adaptation, not a Google spring token.
- Ordinary centered overlays use the common fade/scale presentation. Volume
  values and bar width update immediately; its only animation is a 100ms fade.
- Successful Quickshell reloads are silent in both the shell and gallery. Reload
  failures use an input-transparent black notice at the bottom right for eight
  seconds; black is an explicit owner preference here. Details remain in logs.
- The barless desktop and assigned shortcuts stay intact. No persistent toolbar
  or extra explanatory footer is needed to advertise standard keyboard behavior.
- WASD aliases supplement arrows only outside text editing.

## Widget Standard

This is the mandatory architecture and behavior contract for **every** existing
and future Foundation surface. The
[implementation comparison](architecture/widget-audit.md) records the source
audit and migration boundaries. Shared behavior is mandatory within a category;
different functions do not require identical windows or timers.

| Category | Members | Common behavior | Intentional differences |
| --- | --- | --- | --- |
| Centered interactive popup | Launcher, Clipboard, Bluetooth, Power | SurfaceRouter + PopupLifecycle; shared backdrop, bounds and enter/exit tokens; focus on open; Escape/outside dismissal | Search focus, confirmation/back stack, busy safety and device shutdown remain domain-specific |
| Interactive sidebar | Control Center, Kitty/btop | Shared side geometry/timing; reversible motion; other applications usable when not explicitly focused | QML SidebarMotion versus native terminal motion; btop saves before retirement; do not force an outside-click scrim onto sidebars |
| Embedded interactive view/control | Nothing pages, CC audio/network/wallpapers, switches/choices/sliders | Parent owns window; common control input/focus/state; back restores invoking control | A device session can require an explicit stop/readback handshake; sliders consume horizontal adjustment rather than navigation |
| Transient passive feedback | Volume, Transparency notice, notifications | No keyboard focus theft; concise semantic feedback; bounded lifetime; existing provider/IPC | Volume has 100ms fades and instant values; Mako owns native notification interaction/timeout; notices never perform audio work |
| Persistent passive component | Clock, modal/overview backdrop; explicit diagnostic probe | Input-transparent/no keyboard focus; event/minute updates; explicit owner/disposal | Shared blur survives popup handoffs; per-output wallpaper background remains mapped; clocks need no Rust backend |

### Lifecycle and ownership contract

Interactive sidebars are independent persistent views while open. Opening a
popup or the other sidebar MUST NOT dismiss them. Their own shortcut or explicit
close action controls their lifetime; centered popups retain mutual replacement.

- Composition owns creation, target output and final destruction. SurfaceRouter
  remains the modal intent arbiter; `PopupWindow` owns centered window/input/scrim
  setup, `PopupCard` owns card motion and `PopupLifecycle` owns presentation
  state and teardown readiness. Neither owns hardware/system truth.
- These are actual shared implementations, not templates to copy. Finite Rust
  requests use `ControlRequest` for parsing, request phase and errors;
  `WidgetStatus` presents loading/empty/error states. Domain schemas and
  mutations remain with their Rust modules; persistent streaming sessions keep
  their explicit protocol rather than pretending to be one-shot requests.
- `initialize` creates presentation/projection once per actual owner lifetime.
  It MUST NOT replay a database migration, discovery or a system mutation merely
  because a window is being reopened. Use an existing cache/projection and
  bounded explicit recovery when unavailable.
- `present()` requests open/reopen and cancels obsolete close completion.
  `dismiss()` requests close even while a backend request runs. Same-shortcut
  toggle belongs to the router, not a second widget-local toggle machine.
- State proceeds opening → open → closing → disposed. A reopen retargets the
  current values. First entrance begins at a queued window frame, not a guessed
  delay. Keyboard input is usable before entrance animation finishes.
- One disposal owner waits for both exit timing and safe resource release.
  Hidden handoff exits must finish without a mapped frame clock. A retained
  backend request may complete offscreen; an unrelated destination opens at once.
- Double open/close, held keys and rapid repeated shortcuts must be deterministic.
  Auto-repeat is ignored for toggles, activation, dismissal and destructive actions.
- Close stops view refresh work and releases focus immediately when allowed.
  Dispose releases watchers, handlers and owned processes. Never destroy a
  mutating request to achieve an animation, or keep idle polling to simplify reopen.
- Power/session actions can finish offscreen. Nothing transport shutdown and
  Transparency restoration still follow their domain cleanup rules.

### Focus, keyboard and geometry contract

Search gets text focus; other menus select the first useful enabled item.
Embedded views bookmark the invoking control by stable identity. Escape closes
the innermost dismissible menu/confirmation first, then the parent. Outside click
uses the same guarded dismiss method. Plain lists clamp at the ends; do not wrap
silently. Arrows/WASD navigate outside editors; Enter/Space activate once;
sliders and editable fields retain their specialized keys and Tab escape route.

The window manager restores external application focus after a popup relinquishes
it; QML MUST NOT guess an application/window ID or force an unrelated window into
focus. Offscreen tests can prove release and local bookmark restoration, not
physical compositor focus. Passive surfaces never request exclusive focus.

Use `Material.popupWidth/popupHeight` for centered output bounds. Prefer existing
geometry tokens; preserve explicit inset, sidebar and readout adaptations.
Animations use shared timing/effects primitives and reduced-motion behavior.
Do not animate live audio values or restart an opening animation on every request.

### State, requests and performance contract

Rust owns system integration, device/process state, persistent configuration,
operations/subscriptions, validation and recovery. QML owns layout, focus,
presentation state and immediate interaction. A clock, hover or selection index
does not need Rust. Existing Quickshell catalogue/BlueZ read-only adapters remain
explicit integration boundaries until incrementally migrated; do not add system
business logic to them.

Each datum has one authority. Separate confirmed backend state, pending request
intent and cached display data. A completed request clears pending state only for
its request/revision. Older snapshots MUST NOT overwrite newer action readback,
reopened state or a disposed view. Use existing JSON CLI/line events/shell IPC;
do not introduce competing generic protocols or duplicate persistent truth.

Loading reserves stable geometry; ready publishes coherent state; empty,
unavailable and error are distinct and keep useful close/back/retry routes.
Stderr or malformed output is not success. A request owner may finish safely
after its view disappears, but must not re-open the view or steal focus afterward.

Prefer subscriptions/file watches over polling. Control Center uses one shell-owned
Rust audio/network event session, independent of lazy view lifetime. Its retained
standalone snapshot fallback is not the production refresh path or a pattern for
new widgets. Never poll closed views. UI handlers must not synchronously decode large images, read
large files, invoke blocking subprocesses or redundantly initialize databases.
Preserve async clipboard thumbnails and its missing-index-only initialization.
Lazy data and caches must remain correct when external state changes.

Use shared surfaces/controls, semantic colors, Google Sans Flex, accent outlines
and the subtle tonal halo. No blurred shadow/effect layers or per-widget palette
derivation. Record any intentional category exception in this standard and its
implementation; test both the common behavior and the exception.

### Migration and acceptance

Audit first, document the common contract, then migrate repeated mechanisms in
small connected batches. Do not independently rewrite every widget or claim the
whole desktop standardized after moving a token. Cover each affected category
with inert Rust/QML fixtures: reversal, rapid handoff, focus, editor keys, async
staleness, external changes, unavailable/error, cleanup and reduced motion.
Keep physical presentation latency distinct from offscreen handler/frame timing.
Run relevant Rust tests, QML offscreen checks, repository checks and release build
before active-session deployment. Hardware actions remain isolated fixtures;
Transparency Mode and its restoration transaction must not regress.

## Existing architecture and ownership

```
Niri binding -> Foundation Rust command -> shell IPC
  -> shell/shell.qml -> SurfaceRouter -> lazy surface
      -> shared QML controls -> validated Rust requests
      <- backend snapshots/results <- native service or process
```

`SurfaceRouter` arbitrates mutually exclusive launcher, clipboard, Bluetooth,
session and control-center surfaces. Clock/volume are non-modal readouts. The
right btop panel remains an explicitly focused, non-modal external panel.

The composition root owns loader lifetime and target output. A surface owns its
current view, focus bookmark, pending presentation request and close state.
`superseded` hides an outgoing window and releases input without killing its
backend owner. `ModalBackdrop` owns the centered-popup session blur and dim layer independently
of card windows. It remains mapped across handoffs; popup windows use transparent
local scrims and no independent compositor blur. It is input-transparent on the
Top layer beneath Overlay cards, so it cannot blur an incoming card. Only the
incoming content animates. Hidden sidebar exits settle without relying
on a mapped frame clock.
A shared control owns local hover/press/drag state only. Never write backend truth
from a delegate or infer action success from a click.

A view can disappear while an operation finishes. Separate “not visible” from
“safe to destroy.” Retain an owner until the native response is collected or
cancelled. Never launch duplicate device operations on rapid activation.

## Tokens and layout

Use `Material.colors`, `Material.type`, `Material.shape`, `Material.control`, `Material.state`, `Material.motion` and
`Theme.typography`, `Theme.spacing`, `Theme.timing` rather than local constants.
Rust generates palette roles; QML must not independently tint wallpaper colors.
`theme/current/semantic.json` is the runtime palette, with a static fallback.

| Purpose | Role/token |
| --- | --- |
| Panel/card | `surface_container_low` |
| Filled field | `surface_container_highest` |
| Selected row | `secondary_container` / `on_secondary_container` |
| Primary action/checked switch | `primary` / `on_primary` |
| Main/supporting text | `on_surface` / `on_surface_variant` |
| Divider/subtle outline | `outline_variant` |
| Error | Material error role; meaningful text as well as color |
| UI font | `Theme.typography.family` |
| Large rounded card | `Material.shape.extraLarge` |

Existing type tokens: headline small 24/32, title large 22/28, title medium 16/24,
body large 16/24, body medium 14/20, label large 14/20, label small 11/16.
Do not change per-control type to compensate for a layout error.

Use common 4/8px rhythm, established 12/16/24px content insets and Material
component measurements. Current standard list rows are 56px one-line and 72px
two-line; compact controls have a 48px input target around a 40px visual.
Keep touch/pointer targets larger than small icons. Constrain sliders to a usable
width rather than filling all available space. Clip scroll content, not focus
rings. Size against available output geometry; long labels elide with full
accessible names, and long lists scroll instead of extending offscreen.

### Minimal headers

Centered menus omit generic application titles and item/availability counters.
Search menus begin with the search field; the session menu begins with actions.
Bluetooth keeps its radio toggle without an icon/title heading; device settings keep device identity,
subpage context, battery and codec status. The Control Center overview omits its
redundant title and close-button row; detail pages retain orientation and a back
action. Escape or the panel shortcut closes it. Bluetooth places the radio toggle
at the top left above the device list, without a title or counter.
Do not remove useful values, errors, safety notices or action labels to achieve
visual minimalism; reclaim the empty header space when deleting text.

Foundation is the owner's familiar daily desktop. Assume knowledge of existing
controls: omit tutorials, obvious action descriptions, implementation/container
explanations and routine stream counters. Keep action names, device identity,
actual state, useful values, errors and destructive-action consequences. Do not
hide operational limitations (such as replay buffer resets) or change accessible
names to achieve a quieter visual layout. The gallery uses the same production
wording; explanatory development guidance belongs in documentation.

## Shared component contract

Use these existing APIs before introducing another control. Extend one common
primitive when multiple callers need the same change.

| Component | Contract |
| --- | --- |
| `PopupWindow` | Centered overlay window, input ownership, initial focus, scrim and lifecycle; `beginPresentation/beginDismissal`, `closeRequested/disposalReady` |
| `PopupLifecycle` | First-frame entrance, reversible open/close, safety gates, one disposal after exit and resource readiness |
| `PopupCard` | Centered card with the single shared popup opacity/scale implementation |
| `ControlRequest` | Finite Rust CLI transport; object JSON by default, explicit exit-only mode, reset response/error, loading/ready/error phase and completion |
| `WidgetStatus` | Shared loading/empty/error text presentation; domain messages remain caller-owned |
| `SurfaceCard` | Tonal rounded surface, no shadow/offscreen effect layer |
| `FocusIndicator` | Shared primary outline decoration; `cornerRadius`, caller-owned visibility; never captures input |
| `SurfaceAnimation` | Retargetable numeric Behavior animation, common default timing/easing; callers choose spatial/effects tokens where applicable |
| `SidebarMotion` | Reversible position/velocity slide; `move(open)`, `position`, `settled(open)`; reduced motion settles immediately |
| `SurfaceRouter` | `surfaces` adapters (`item/alive/open/dismiss/present`, optional `retiring`; `open(handoff)`), `request(name, showOnly)`; last intent wins; immediate visual handoff with retained backend ownership |
| `ExternalSurface` | External-renderer lifecycle adapter using `ControlRequest`; serializes native requests, coalesces queued toggle pairs and prioritizes close; no mirrored native state or polling |
| `ControlButton` | Shared AbstractButton input base: native Space press/release, single Enter/Return activation, no activation auto-repeat, arrows/WASD focus navigation; grid adapters reuse `activateKey` before their spatial navigation |
| `ControlAction` | Button/list action: `text/detail/badge/symbol`, `marked/toggle/compact/iconOnly/destructive`, `clicked`; checked state is backend-owned; destructive uses paired error roles |
| `ControlSwitch` | Backend-owned `marked`, `pending`, optional menu `selected`, `clicked` request and pointer movement; Material switch geometry, no optimistic checked-state mutation |
| `ControlChoice` | Keyboard dropdown: `model/textRole/currentIndex`, `activated`; private `menuIndex` until committed |
| `FoundationSlider` | Shared slider rendering and directional input; `previewRequested(value)` on movement, `commitRequested(value)` once on drag release or per keyboard step; external value updates emit neither. Caller supplies accessible name and owns backend callbacks |
| `ControlVolume` | Audio-specific slider extension with a default accessible name; backend callbacks own actual volume |
| `ControlVolumeRow` | Canonical device/application volume layout; optional label and mute, shared slider/value width, `volumeRequested`/`muteRequested`; caller owns confirmed state |
| `FoundationRangeSlider` | Native two-handle range input with shared slider roles, geometry and RTL-aware Left/Right/A/D adjustment; W/S moves focus; preview and commit signals never change recording configuration |
| `ControlTimeField` | Accessible minutes/seconds/milliseconds editor with input validation; owner clamps source bounds |
| `ReplayTimeline` | Thumbnail strip, visual selected range, range handles and scrubber for an immutable media snapshot; selection never changes buffer length |
| `ReplayEditor` | Finite protected-snapshot, preview and export requests; source retained on failure; reports saved only after backend validation |
| `FoundationScrollbar` | Compact shared scrollbar presentation; view owns scrolling and visibility |
| `ControlGroup` | Common group surface and layout |
| `ApplicationRow` | Shared menu/device setting row, explicit selected/pending/confirmed/setting states, activation signal |
| `ClipboardRow` | Clipboard representation and pin action; no independent storage or content parsing |
| `SearchInput` | Real text input with selection, caret and keyboard editing; never consume WASD/Space as global navigation |
| `SelectionWheel` | A single selection-list wheel owner; accumulates steps within a gesture, discards residue when disabled/gesture ends |
| `SurfaceFooter` | Hidden unless actionable/status content is necessary; not a permanent instruction legend |
| `WallpaperGrid` | Four-column preview grid and keyboard selection; Rust supplies cached previews and apply results |

Shared dialog/menu/scroll/focus behavior must follow the sections below even
where implemented using Qt Quick Controls and these existing primitives. Do not
create an unused parallel component library or migrate a control by renaming it.

## Keyboard and focus

1. On open, place focus deliberately: search in search surfaces; first useful
   enabled device/action elsewhere. Do not default to Manage over a device.
2. Arrows navigate according to visible geometry. W/A/S/D are aliases outside
   editors. Enter and Space activate a focused action exactly once.
3. In an editor, preserve typing, Space, selection, copy/paste and Ctrl shortcuts.
   Arrow interception must match the editor's documented list-search behavior.
   Never install a parent `Keys.BeforeItem` WASD handler around arbitrary editors.
4. A horizontal slider uses Left/Right or A/D to adjust; Up/Down or W/S leave the
   slider. Tab/Shift+Tab must always offer an escape route. Space must not also
   trigger mute/a parent action when adjusting the slider.
5. Menus move a provisional selection; activation commits; Escape cancels and
   restores the invoking control. Clamp at boundaries, no unintended wrap.
6. Escape returns one internal level first, then dismisses the window. Ignore
   auto-repeat for activation, dismissal, destructive actions and toggles.
7. Save focus by stable device/action/item identity, not a mutable list index.
   On return, restore that identity; if removed, choose the nearest valid action.
8. Every interactive control must be reachable through Tab and a logical spatial
   route, including pin, clear, cancel, dropdowns and secondary actions. Hidden
   and disabled controls must not receive navigation focus.

Use a common primary-colored visible keyboard focus indicator and Material state
layers. Focus, selected, checked, pending and hovered are different states. A
checked setting needs a switch/check/value marker, not color alone. Icon actions
need accessible names. Readouts must not steal keyboard focus.

## Pointer, wheel and scroll ownership

One event has one owner. A selection list consumes wheel input **only in its
bounds**; its enclosing card must not install another handler for the same list.
Headers, switches and unrelated controls must not navigate a hidden list. A wheel
step changes selection/scroll, never a setting value without explicit adjustment.

Discard partial gesture accumulation when a handler is disabled or its gesture
ends; never carry fractional wheel input into another view. Ignore horizontal
wheel input when only vertical selection is supported. Nested scrolling must
have a declared boundary policy: consume inside the active list, never forward
to an unrelated sibling. Qt Quick controls retain their own popup/drag ownership.

Moving content under a stationary pointer must not replace keyboard/wheel
selection through a newly created hovered delegate. Enable pointer selection on
actual pointer movement; reset that guard when entering/restoring a view. A drag
grabs its initiating control through release/cancel. Releasing over another row
must not activate that row.

Bluetooth/Nothing controls previously had both card-wide and list wheel handlers;
only the list should own selection scrolling. Keep that regression covered.

## Motion and lifecycle

States are hidden -> opening -> open -> closing -> hidden. Internal navigation
has one current view and one destination; new input replaces an obsolete intent.

- Input works during opening. Never wait for animation completion to dispatch a
  legitimate control action.
- Same shortcut during opening requests close. During closing it reopens from
  the current rendered value. Holding the shortcut must not synthesize toggles;
  Niri bindings use `repeat=false`.
- Different modal requests replace the visible/input-owning surface immediately.
  Hide the outgoing window before opening the next; do not chain its full exit
  and the incoming entrance. Retain hidden owners only until their backend work
  and cleanup finish. A requested target still shutting down reopens after its
  own shutdown. Rapid requests select the most recent destination.
- A busy session action retains its process owner while its popup is hidden.
  Release input during dismissal and suppress close callbacks from older presentations.
- Use `Behavior`/`SurfaceAnimation` retargeting. Do not restart an animation with
  `from: 0` while the current opacity is 0.6. Never unload before exit completes.
- Use a single close completion owner. Stop obsolete close timers on reopening.
  Do not leave a timer that later destroys a reopened view.
- Outgoing/incoming internal views must not both accept input. Prefer staged
  replacement or one explicitly owned transition, never independent overlapping
  fades plus independently resized cards.
- Changes to status/value are immediate. Do not animate volume/progress values
  that must follow keyboard repeat. Animate emphasis/presentation separately.

`Theme.timing` holds desktop presentation durations; `Material.motion` holds
bounded effect/legacy durations, and `Material.springs` holds physical presets.
`SpringValue` retains position and velocity when retargeted. All new component
motion must have a production-component gallery example. `Theme.reducedMotion`
settles in-flight effects as well as spatial motion. Use `PagePane` for staged
internal-page slides/fades and input ownership, `ContentReveal` for collapsible
sections, and `PressFeedback`/`InteractionPulse` for activation feedback. Their
production gallery examples must use these same components. Outgoing pages block
input without changing controls to disabled styling or cutting off press feedback.
Reduced motion reduces timed presentation to zero and settles running springs immediately.
The native `ui-preferences` command reads `enable-animations` on demand; the shell
refreshes it at startup and on surface requests, without a preference-watcher
process. `DF_REDUCED_MOTION=1` is an explicit override. Unknown preference reads
retain the last known value. Sidebar motion settles immediately in this mode.
No replacement action/confirmation is skipped merely because its animation is off.

The external Kitty monitor has native Rust motion; keep its behavior aligned with
shared sidebar settings without reimplementing btop in QML. Its independent
renderer is an explicit boundary, not proof that QML reduced motion covers it.

## Backend requests and changing state

Rust validates command arguments, device identity and capabilities. QML tracks
pending action IDs and displays the confirmed result. Do not optimistically mark
a toggle successful until backend confirmation, unless rollback is explicit and
tested. Errors keep a meaningful retry path and are not swallowed by a fade.

Use stable IDs, bounded queues and one owner per response. Discard stale readbacks
by revision/request ID. Loading must reserve stable layout and commit coherent
snapshots; do not successively reveal partially loaded setting rows. Disconnects
must disable invalid controls, cancel stale presentation and preserve a useful
back/close path. A removed device must not make an old index target another device.

Backends should be on demand; lazy surfaces must release polling/processes when
closed, except an already-owned request finishing safely. Control Center's
shell-owned read-only event projection is an explicit ownership exception:
audio/network values must stay current before a view exists. It blocks when
healthy and idle, has no hidden UI or independent service lifetime, and releases
its owned subscriptions with the shell. This does not permit closed-view polling.
No new permanent daemon for UI convenience. Color mapping, file parsing, system calls and persistence
belong in Rust; presentation-only navigation can remain in QML.

## Window behavior and states

- Centered menus: deliberate target output, constrained size, scrim, outside click
  dismisses, Escape returns/closes; no window shadows.
- Sidebars: full-height flush edge, shared geometry, on-demand layer-shell focus;
  other windows remain usable when the panel is not explicitly focused.
- Dropdown/dialog: close/cancel restores invoking focus; underlying input blocked
  only for the duration of that modal view.
- Loading: stable geometry and a quiet status, no fake selectable placeholders.
- Empty: one useful explanation; keep navigation/close available.
- Error: readable cause and appropriate retry/back; do not hide it in secondary
  debug text or clear it before it can be understood.
- Disconnected/unavailable: show confirmed status and disable invalid actions.
- Busy: feedback on the affected control; do not freeze unrelated navigation.

## Implementation examples

Correct: `color: Material.colors.surface_container_low` with `SurfaceCard`.
Incorrect: a local blue-gray literal and a new `MultiEffect` drop shadow.

Correct: `Behavior on opacity { SurfaceAnimation { duration: Theme.timing.exit } }`
with an owned close completion cancelled by `present()`.
Incorrect: delayed `Qt.callLater`/Timer destroys the loader regardless of reopen.

Correct: list owns `SelectionWheel { onStepped: delta => navigate(delta) }`.
Incorrect: identical handlers on both the list and its full card.

Correct: a row sends a stable device ID to Rust and reflects the result.
Incorrect: a delegate writes a settings file or shells out using label text.

Correct: WASD aliases in a non-text menu, Enter/Space activate only the focused
control. Incorrect: global Space/WASD handlers consume search text.

## Verification and change checklist

Use production components in an offscreen Quickshell host, replacing only Wayland
transport and real backend actions. Never test actual power/session actions,
updates, Bluetooth reconnections, or clearing the user's clipboard history.
Use Rust tests for native backend behavior and QML fixtures for UI interaction;
Python tests are appropriate where they offer a concrete benefit.

For each affected surface verify:

- [ ] Shared tokens/components; no shadows or local palette substitutes.
- [ ] Open/close/reopen before completion; rapid different-surface requests.
- [ ] One visible modal destination and no obsolete unload callbacks.
- [ ] Keyboard-only primary and secondary actions; editor exceptions.
- [ ] Focus entry, submenu return, removed selected item and empty list.
- [ ] Wheel over list vs header/sibling; nested scroll; partial gestures.
- [ ] Pointer movement vs content moving beneath a stationary pointer.
- [ ] Pending action, backend failure, disconnect and stale response.
- [ ] Reduced motion: no animation delay, no lost completion signal.
- [ ] Large text, long names, output constraints, accessible labels/state.
- [ ] No idle transition timer or unnecessary process when closed.

Run `tests/test-material-widgets`, relevant Rust tests, QML lint/format and changed
script checks. `scripts/check` covers repository formatting/native validation.
A component fixture does not certify all window-manager behavior. Report coverage
and remaining gaps precisely; never document planned behavior as implemented.

### Text-size preview and shared control geometry

The gallery can change `Material.textScale` independently of composition zoom.
The default remains 1; this process-local preview does not write user settings.
Typography and line-height roles scale together, clamped to 75–200%. This range
is a Foundation preview policy, not an official Material token. Minimum hit
targets remain unchanged. Shared action and dropdown heights must accommodate
the scaled line heights; icon-only actions keep their established target size.
Gallery containers must bound their children and wrap descriptive text at narrow
widths. Elision in constrained single-line actions remains intentional, with
complete accessible names. This does not certify native/system-wide text scaling.

### Shared slider input

Single-value, volume and range controls share `SliderInput.adjust` for horizontal
arrows/A/D and Home/End. Up/Down/W/S navigate focus. Range endpoints use the same
operations within their noncrossing/minimum-span bounds. A changed keyboard step
previews and commits immediately; a pointer drag previews continuously and commits
once on release. External readback emits neither request. Wheel input scrolls the
containing view rather than changing values. Modified adjustment keys must not
fall through into native value changes. Audio can apply preview requests live;
this domain policy does not replace the shared gesture or commit contract.

Application stream models must retain delegates by serial during readback and
reordering. Never replace their entire array model while a slider can be pressed.
Device/application volume readback must not override a pointer-owned value until
release. Track/handle geometry comes from the same Material control roles.

### Focus in scrollable surfaces

Use `FocusViewport` for focus reveal in ordinary Flickable content; the gallery
and Control Center share this implementation. It maps full control bounds into
content coordinates, including scaling, and clamps scrolling to valid bounds.
Unrelated popup/surface focus must not move the viewport. Resize/content layout
can reveal the current control while following focus; manual scrolling suspends
that behavior until a new focus target is selected. Do not duplicate coordinate
math in individual surfaces or animate focus reveal behind keyboard input.

`SearchInput` owns the default Tab-focus and disabled-content treatment. Its
`preferredFieldHeight` lets wrappers accommodate shared text sizing while keeping
font rendering in one control. Gallery examples must use these production defaults
rather than adding local focus behavior unavailable in the desktop.

`PopupCard` defaults to filling its parent when used as a Qt Quick Controls
popup background. Top-level desktop surfaces keep their explicit geometry. The
shared `SurfaceCard` fill and palette-derived outline must remain visible in both
contexts; a gallery example with a zero-size background is not acceptable parity.
ReplayTimeline selection decorations use actual range-handle geometry rather
than a second, independently rounded time-to-pixel conversion. Keep thumbnail
scrubbing, keyboard direction and playhead mapping consistent in mirrored layouts.

### Keyboard-only control focus rings

Interactive focus outlines appear for Tab/Backtab, WASD and arrow navigation,
not pointer clicks. Keep pressed, hovered, checked/selected and confirmed state
feedback separate from focus rings. Do not remove persistent popup/card borders.
Shared buttons and single sliders use native visual focus with `PointerFocus`
to update the reason even when the already focused control is clicked. Range
handles keep native pointer ownership and track keyboard focus without inserting
another pointer grab. Use `Material.restoreFocus` for explicit reason propagation;
a plain forceActiveFocus call can leave the previous reason on an already
focused control. Legacy Bluetooth selection marks its keyboard origin separately
from pointer selection. Popup examples preserve the origin on open/return.

### Shared dropdown contract

ControlChoice owns one keyboard/pointer menu policy for the gallery and desktop.
Up/Down/W/S and Home/End move the private menu highlight; Enter/Space commits
once. Escape or Tab closes without committing; Tab continues focus traversal.
Opening or closing preserves the current input origin, so pointer highlights do
not acquire a keyboard ring. Real pointer motion can take over from the keyboard;
stationary hover caused by scrolling/reflow must not steal its selection.

Disabled or newly empty models close an open menu. Empty choices show a readable
placeholder and accept neither keyboard nor pointer activation; their empty-only
pointer guard leaves populated native selection untouched. Menu surfaces reuse
SurfaceCard's palette-derived outline. Keep disabled states on shared roles.
