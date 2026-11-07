# Orbit — Adaptive desktop launcher

Build a Windows desktop application in Rust that gathers shortcuts into one small floating node. Opening the node reveals an elegant curved fan of icons. Frequently used shortcuts appear first and larger, while every other shortcut remains accessible through categories and search.

## Visual design

Use the original Orbit concept image as the visual reference. Reproduce the launcher shown in the main screenshot; exclude the presentation sidebar, headings, and explanatory arrows.

The interface consists of:

- A small circular graphite node containing four white dots.
- An upward fan of individual translucent charcoal tiles.
- Rounded corners, fine borders, restrained shadows, and real application icons.
- Larger tiles near the middle for frequently used applications.
- A thin blue outline and restrained glow around the hovered tile.
- Category tabs beneath the fan: **Frequent, Create, Games, Files**.
- A compact **Search shortcuts…** field.
- An **All shortcuts · [count]** button.

Keep the actual desktop wallpaper visible behind the launcher. Do not bake the reference wallpaper into the application.

Avoid additional decorative graphics. Any radial shading visible in the reference should remain extremely faint. Nothing should pulse, rotate, or glow continuously.

Use a roughly 52-pixel node and a fan approximately 750–950 pixels wide at normal display scaling. Adapt the layout to available screen space.

## Opening and closing

Clicking the node opens the fan. Clicking outside it, pressing Escape, or launching an item closes it.

A configurable global keyboard shortcut opens Orbit and focuses search. The same shortcut must work when the node is hidden.

The node can be dragged to a new position. Remember its monitor and location. Near a screen edge, adjust the fan’s direction and size to keep every item accessible.

Orbit should stay unobtrusive over the desktop and yield to full-screen applications by default.

## Smooth animation

Opening should feel like icons unfold from the node into their positions:

- Opening: approximately 250–320 milliseconds.
- Closing: approximately 180–240 milliseconds.
- Slight stagger between tiles, completing within the opening duration.
- Smooth position, scale, and opacity transitions.
- Hover enlargement of approximately 8%, without moving neighbouring targets.

Animations must be interruptible. Reversing an action midway should transition smoothly from the current position.

Aim for fluid movement at the display’s refresh rate, with no visible stutter during icon loading. Respect reduced-motion settings.

## Adding shortcuts

Dragging one or more desktop items onto the node adds them to Orbit.

While a compatible item is dragged over the node, show a clear drop highlight. After dropping, briefly confirm the addition and animate the new icon into the collection.

Support application shortcuts, executable files, folders, documents, and web links. Preserve shortcut arguments, working directories, and custom icons.

Adding an item stores a reference or managed copy of the shortcut. It must not move or delete the original item.

Detect duplicates and explain when an item is already present. Allow users to rename an entry, replace its icon, choose its category, or remove it from Orbit.

Removing an entry must never uninstall its application or delete its target file.

## Usage tracking and ranking

Track usage locally in the background whenever an item is activated through Orbit.

Store each item’s activation count and last-used time. Do not monitor activity in other applications or count launches performed outside Orbit.

The **Frequent** view shows the top ten items by activation count. Make this limit configurable.

Place the highest-ranked items near the centre of the fan. Enlarge the top three moderately; every remaining item must still be comfortable to click.

Important behaviour:

- Never reorder icons while the fan is open.
- Apply ranking changes the next time it opens.
- Keep ties in a stable order.
- Allow favourites to be pinned into fixed positions.
- Offer an option to freeze the arrangement completely.
- Provide controls to reset usage history.

Until enough usage exists, use pinned items followed by a stable initial order. Do not invent usage statistics.

If Windows rejects a launch request, show a brief error and do not increase its usage count.

## Automatic organisation

Assign new items to sensible groups using available shortcut and application information. Suggested initial groups are Create, Games, and Files.

When classification is uncertain, keep the item in All shortcuts rather than forcing an incorrect category. Users can override any assignment and create their own groups.

Frequent is a calculated view across the whole collection.

Search covers all items, regardless of category or ranking. It should support partial names and keyboard navigation.

## Idle behaviour

After inactivity, collapse the fan and fade the node completely out. Start with a configurable delay of around 15 seconds.

Restore the node through the global shortcut or an optional activation area around its saved position. Show the node during compatible drag operations so it remains an available drop target.

When hidden, Orbit should produce no continuous animation and avoid unnecessary rendering.

Provide an optional, reversible setting to hide Windows desktop icons. Preserve the user’s previous setting and provide a clear way to restore it.

These features reduce Orbit’s persistent screen content; they do not guarantee protection from display burn-in.

## Reliability and settings

- Build application logic and UI in Rust.
- Store the collection, preferences, and usage history locally.
- Save changes safely and recover from an interrupted write.
- Cache application icons to keep opening responsive.
- Handle missing targets with a repair option.
- Support multiple monitors and different display scaling settings.
- Remain usable after a monitor is disconnected.
- Support keyboard navigation, readable labels, and reduced motion.
- Provide a system-tray menu for settings, showing the node, and quitting.
- Make launching at Windows sign-in optional.
- Include export and import for configuration backups.
- Avoid requiring administrator access for normal operation.

## Completion criteria

The first release is ready when:

1. The expanded launcher closely matches the original Orbit reference.
2. Dragging multiple shortcuts onto the node adds them without altering originals.
3. Usage counts persist after restarting and correctly determine the top ten.
4. Ranking never moves a target during interaction.
5. Opening, hovering, and closing remain smooth with a large shortcut collection.
6. Search and keyboard navigation reach items outside the top ten.
7. Idle hiding leaves no visible Orbit content.
8. The layout remains accessible across screen edges, monitor changes, and display scaling.