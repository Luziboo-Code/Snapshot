import os

OUT = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "assets", "icons")

def svg(body):
    return ('<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" '
            'fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" '
            'stroke-linejoin="round">' + body + '</svg>\n')

ICONS = {
    "window.svg": svg('<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M3 9h18"/><path d="M6.5 6.5h.01M9.5 6.5h.01"/>'),
    "desktop.svg": svg('<rect x="2.5" y="3.5" width="19" height="13" rx="2.2"/><path d="M8 21h8M12 16.5V21"/>'),
    "region.svg": svg('<path d="M4 8V5h3M17 5h3v3M20 16v3h-3M7 20H4v-3"/><path d="M12 9v6M9 12h6"/>'),
    "image.svg": svg('<rect x="3" y="4" width="18" height="16" rx="2.5"/><circle cx="8.5" cy="9.5" r="1.6"/><path d="M21 15l-4.8-4.8L6 20"/>'),
    "video.svg": svg('<rect x="3" y="5" width="13" height="14" rx="2.5"/><path d="M16 10l5-3v10l-5-3z"/>'),
    "camera.svg": svg('<path d="M4 8h3l1.5-2h7L17 8h3a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2z"/><circle cx="12" cy="13" r="3.2"/>'),
    "pin.svg": svg('<path d="M9 4h6l-1 6 3 3H7l3-3z"/><path d="M12 13v7"/>'),
    "pin-off.svg": svg('<path d="M9 4h6l-1 6 3 3H7l3-3z"/><path d="M12 13v7"/><path d="M4 4l16 16"/>'),
    "play.svg": svg('<path d="M8 5.5v13l11-6.5z" fill="currentColor" stroke="none"/>'),
    "stop.svg": svg('<rect x="6" y="6" width="12" height="12" rx="2.2" fill="currentColor" stroke="none"/>'),
    "record.svg": svg('<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="4.2" fill="currentColor" stroke="none"/>'),
    "folder.svg": svg('<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>'),
    "refresh.svg": svg('<path d="M20 5v5h-5"/><path d="M19.2 10A8 8 0 1 0 20 15"/>'),
    "send.svg": svg('<path d="M21 3L10.5 13.5"/><path d="M21 3l-6.5 18-4-8-8-4z"/>'),
    "search.svg": svg('<circle cx="11" cy="11" r="7"/><path d="M16.2 16.2L21 21"/>'),
    "check.svg": svg('<path d="M4.5 12.5l4.5 4.5L19.5 7"/>'),
    "clock.svg": svg('<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3.2 2"/>'),
    "sparkle.svg": svg('<path d="M11 3l1.8 4.9L17.8 9.7l-5 1.8L11 16.5l-1.8-5L4.2 9.7l5-1.8z"/><path d="M18.5 15.5v4M16.5 17.5h4"/>'),
    "minimize.svg": svg('<path d="M5 12h14"/>'),
    "maximize.svg": svg('<rect x="5" y="5" width="14" height="14" rx="1.5"/>'),
    "close.svg": svg('<path d="M6 6l12 12M18 6L6 18"/>'),
    "chat.svg": svg('<path d="M4 5.5h16v10.5H9.5L4 20z"/><path d="M8 9.5h8M8 12.5h5"/>'),
    "shield.svg": svg('<path d="M12 3l7 3v5c0 4.5-2.8 8-7 10-4.2-2-7-5.5-7-10V6z"/><path d="M8.8 12l2.2 2.2 4.2-4.4"/>'),
    "eye.svg": svg('<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="3"/>'),
    "info.svg": svg('<circle cx="12" cy="12" r="9"/><path d="M12 11v5.5M12 7.5h.01"/>'),
    "alert.svg": svg('<path d="M12 3.5L2.8 19.5h18.4z"/><path d="M12 9.5v4.5M12 16.7h.01"/>'),
    "target.svg": svg('<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="3.2"/>'),
    "trash.svg": svg('<path d="M4 7h16M9 7V4.5h6V7M6.5 7l1 12.5h9L17.5 7M10 11v5M14 11v5"/>'),
    "sliders.svg": svg('<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>'),
    "bolt.svg": svg('<path d="M13 2.5L5 13.5h6L10.5 21.5 19 10.5h-6z"/>'),
    "move.svg": svg('<path d="M12 3v18M3 12h18"/><path d="M9 6l3-3 3 3M9 18l3 3 3-3M6 9l-3 3 3 3M18 9l3 3-3 3"/>'),
    "terminal.svg": svg('<path d="M4 17l6-6-6-6"/><path d="M12 19h8"/>'),
}

LOGO = ('<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 32 32">'
        '<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">'
        '<stop offset="0" stop-color="#3B82F6"/><stop offset="1" stop-color="#1D4ED8"/>'
        '</linearGradient></defs>'
        '<rect x="1" y="1" width="30" height="30" rx="8" fill="url(#g)"/>'
        '<path d="M8 12V8h4M20 8h4v4M24 20v4h-4M12 24H8v-4" stroke="#fff" stroke-width="2.6" '
        'stroke-linecap="round" stroke-linejoin="round"/>'
        '<circle cx="16" cy="16" r="5.6" fill="#fff"/>'
        '<circle cx="16" cy="16" r="3.6" fill="#EF4444"/></svg>\n')

os.makedirs(OUT, exist_ok=True)
for name, content in {**ICONS, "logo.svg": LOGO}.items():
    with open(os.path.join(OUT, name), "w", encoding="utf-8") as f:
        f.write(content)
print(f"wrote {len(ICONS) + 1} icons into {OUT}")
