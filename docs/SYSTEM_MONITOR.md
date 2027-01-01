# System monitor

The system monitor shows how busy the computer is while the tools work: processor, memory, graphics, network, disk and storage. It follows the one of Javis v0.118.0. It starts off. Turn it on under **Settings → General → Experimental features**.

![The System page with this computer and two made-up devices from a Hub.](assets/system-monitor-fleet.jpg)

## Where it is

- **Dashboard.** The **System** tab has a line for each part of the last minute, five or fifteen minutes. Below them are the busiest programs, with a search and a view that groups them by app. Select a program to see its figures over time. The button with the two bars pauses the page. Beside **This device** is how many sessions are running. Select it for the models that write now and how fast.
- **Home.** Turn on **System** under **Settings → Main**. It shows the last minute of the processor, memory and graphics, and what goes over the network and the disk.
- **Edge Dock.** Add an item under **Settings → Window → Edge**. Each part has a ring on the rail, and its card has the last minute. The cards of the processor, memory and disk name the two busiest programs. **All devices** lists every computer.

Select the section on Home or an item on the rail to open the Dashboard page.

On Windows the figure of a program’s disk use counts everything it reads and writes, also from the cache, as Windows reports it. **Storage** is how full the drive with your home folder is. The app looks every 30 seconds. Other drives don’t count.

Temperatures and power only appear where the computer tells them without extra rights.

## Other computers

A computer can share its totals with your Hub. Turn on **Share totals with Hub** under **Settings → Multi-device Sync**. It’s a choice of its own and starts off. It holds for that Hub and that device name, so another Hub asks again. The Hub needs a secret.

Only the totals go to the Hub: the shares of the processor and graphics, the memory in use and its size, the bytes per second of the network and the disk, and the size of the drive with the home folder and how much of it is free. **The names of programs never leave the computer.** The Hub keeps the last reading in memory for 45 seconds and writes nothing to a file.

A computer sends every ten seconds while someone looks at the other devices, and otherwise every 30 seconds. The headless agent does the same with `--system`. [Headless agent](HEADLESS_AGENT.md#share-how-busy-the-computer-is)

The Rust Hub and the Hub of Javis can both pass the readings on, from v0.117.0 on and with storage from v0.118.0 on. An older Hub doesn’t know them.

## What it costs

The app reads nothing while no part of the monitor can be seen and nothing is shared. While one can be seen, it reads once a second, and the programs about every three seconds. It stops 15 seconds after the last look. In a debug build a reading takes about 2 ms, or 5 ms with the disk and the graphics, and the list of 457 programs took about 4 ms.

## What differs from Javis

- The clock below a line always has 24 hours.
- In a window as narrow as 240 pixels, the names on Home stand above their figures. In Javis’s app they overlap there.
- In a narrow leaderboard and in the Dock the texts follow the size chosen in Settings.
