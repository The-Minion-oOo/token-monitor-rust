# Yearly recap on Windows

The **Recap** tab of the Dashboard tells a year of usage as one short animation. Every scene is made of the same particles, and each particle stands for a fixed number of tokens. It follows the recap of Javis v0.114.0, with the same scenes, figures and limits.

## The story

Chapters without enough to tell are left out, such as **Projects** when no project is known, or **Value** without a subscription that returned at least what it cost. The full story has the year, active time, tools, models, the hour most sessions start, the busiest day, projects, what the AI wrote, subscriptions and a summary.

- **Begin** or **Autoplay** plays all of it in about two minutes. Pause it at any time, or choose a chapter from the line at the bottom.
- Use the left and right arrow keys, or Page Up and Page Down, to move, and Space to play or pause. A click on the picture goes on too. A step forward first finishes what a scene is still doing.
- In the clock scene, drag the hand to your guess before **Reveal**. Drag any other picture to turn it.
- With more than one year of usage, choose the year or the last 365 days at the bottom left. **Hide names** replaces the names of projects, sessions and devices with letters.

The device menu in the header applies here as well. Session times and projects of another device appear when it shares session details and project names with the Hub. It only shares those of this month, and the page says so. Titles of its sessions aren’t shown. If no other device shares its sessions, these chapters are about this computer alone, and the page says that instead. **Value** needs every device, because subscriptions aren’t kept by device.

The most sessions at once and the longest run can’t be split by year afterwards. The app notes them for the current year in its data folder while that year is all there is, from this computer’s history and from the histories the Dashboard reads from a Hub. Without a note, a later year leaves them out.

## The card

The last scene has a card with the picture and a few figures. Choose 4:5, 1:1 or 16:9, dark or light, and whether it shows the cost. **Save image** asks where to put the file, and the button with the two sheets puts the picture on the clipboard. The card never has project names, session titles or what I paid.

## The video

**Save video** records the story as a film with the shape and the theme of the card. It draws every frame by itself, so it doesn’t matter how fast the computer is, and nothing is uploaded. A minute of film took about five seconds here and has about 75 MB. The button at the bottom stops it.

Windows and macOS make an MP4 with the encoder of the system. On Linux the app uses GStreamer. It makes an MP4 where the plugins for H.264 are installed, and a WebM otherwise. Without GStreamer the app says so.

## The invitation

From December 15 to January 31 the app offers the recap on Home and in the tray menu. [Windows Home](WINDOWS_HOME.md)

## What it costs

Nothing is read or worked out before the page is opened. The page reads the history once a visit and again after **Refresh**. New usage in between doesn’t change a story that is on.

The picture only draws while something moves. It comes to rest about half a minute after the last scene or two seconds after a pause, and then it draws nothing. Leaving the page, minimizing the window or closing it frees the particles, the textures and the figures. With Windows animations off, each scene stands still from the start and playback goes from one to the next.

If the graphics driver can't run the particle renderer, Recap uses a lighter 2D view. Playback, chapter changes, and saving and copying the card still work.

[Comparison with Javis](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#yearly-recap)
