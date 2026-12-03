# Project skills

Design skills for work on the desktop app, copied from their authors'
repositories without edits (only `gnome-gui`'s two GTK lint scripts are left out). Agents in this workspace get them as project skills. They are
third-party text and keep their own licences, which are not this project's
MIT/Apache-2.0.

| Folder | Source | Commit | Licence |
|---|---|---|---|
| `emil-design-eng`, `apple-design`, `review-animations` | https://github.com/emilkowalski/skills | `f2a50de` | MIT (`LICENSE` in each folder) |
| `macos-design-guidelines` | https://github.com/ehmo/platform-design-skills (`skills/macos`) | `38dad6e` | MIT (`LICENSE` in the folder) |
| `gnome-gui` | https://github.com/hanthor/gnome-gui-spec | `f9e8f34` | Apache-2.0, as its README states; `reference/hig/` mirrors the [GNOME HIG](https://developer.gnome.org/hig/) under CC-BY-SA, and `audits/` quotes other apps under their own licences |

Most of their rules are written for the web, SwiftUI or GTK. The desktop app is
none of those (Rust on Rune), so take the numbers and conventions, not the code.

To update one, copy the folder again from its source and change the commit here.
