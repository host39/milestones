# Performance Baseline

Written by `report.py` from the files in results. Do not edit it by hand. README.md explains the numbers, what they do not cover and how to repeat them.

Measured on 2026-12-23 on a cloud machine with 4 cores (Intel(R) Xeon(R) Processor @ 2.30GHz) and 16 GB of memory. Heavy use is 32 connections that send requests back to back for 30 seconds. A server had 2 cores, Postgres 1.

## Server Memory, Start and Size

The 18 servers without the template take 272 MB together while idle. One Postgres serves them all. It took 35 MB right after its start and at most 196 MB during the whole run, most of it cached data.

| Server | Idle MB | Peak MB | After MB | Idle CPU % | First start | Start | Program MB | Database MB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| taskies | 15 | 25 | 18 | 0.0 | 200 ms | 96 ms | 28 | 9 / 11 |
| milestones | 25 | 29 | 28 | 0.0 | 286 ms | 118 ms | 42 | 12 / 14 |
| habits | 16 | 28 | 26 | 0.0 | 155 ms | 89 ms | 17 | 9 / 10 |
| headquarter | 21 | 23 | 23 | 0.0 | 200 ms | 96 ms | 27 | 10 / 34 |
| chisel | 13 | 37 | 31 | 0.0 | 149 ms | 89 ms | 31 | 9 / 44 |
| rolodex | 12 | 17 | 13 | 0.0 | 185 ms | 92 ms | 20 | 9 / 11 |
| copilot | 31 | 34 | 34 | 0.0 | 132 ms | 107 ms | 33 | 11 / 12 |
| homebeats | 17 | 21 | 19 | 0.0 | 217 ms | 92 ms | 31 | 10 / 10 |
| fileso | 13 | 27 | 16 | 0.0 | 186 ms | 103 ms | 20 | 9 / 9 |
| networthdb | 19 | 22 | 21 | 0.0 | 203 ms | 107 ms | 35 | 10 / 11 |
| inkspace | 15 | 24 | 18 | 0.0 | 178 ms | 102 ms | 25 | 9 / 10 |
| morpheus | 14 | 42 | 18 | 0.0 | 160 ms | 93 ms | 24 | 9 / 10 |
| fairshare | 22 | 27 | 26 | 0.0 | 266 ms | 145 ms | 38 | 10 / 12 |
| neighborhood | 15 | 18 | 16 | 0.0 | 190 ms | 94 ms | 25 | 10 / 11 |
| indifit | 13 | 15 | 14 | 0.0 | 157 ms | 82 ms | 23 | 10 / 12 |
| scambuster | 4 | 61 | 7 | 0.0 | 75 ms | 78 ms | 7 | none |
| arke | 3 | 523 | 11 | 0.0 | 75 ms | 74 ms | 7 | none |
| proton-pack | 6 | 7 | 7 | 0.0 | 144 ms | 77 ms | 13 | none |
| template-rust-init | 5 | 7 | 6 | 0.0 | 97 ms | 78 ms | 8 | 8 / 8 |

## Servers Under Heavy Use

100% CPU is one full core, so a server can reach 200%.

| Server | Data | Requests | Per second | Median | Slowest 1% | CPU | CPU ms each |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| taskies | 2,000 tasks | Full and small syncs, new tasks | 123 | 262 ms | 342 ms | 94% | 7.91 |
| milestones | A project with 500 tasks | The task list, new goals | 444 | 74 ms | 93 ms | 44% | 1.01 |
| habits | 20 habits, 1,680 days ticked | Habits, full sync, summary, ticks | 298 | 106 ms | 147 ms | 49% | 1.69 |
| headquarter | 20 devices, a week of values | Device list and history | 930 | 36 ms | 51 ms | 80% | 0.89 |
| chisel | 3 sample homes, 50 projects | Project list, a home with a picture, new projects | 540 | 57 ms | 109 ms | 82% | 1.53 |
| rolodex | 1,000 encrypted contacts | Full download, new contacts | 249 | 128 ms | 154 ms | 77% | 3.21 |
| copilot | 200 chats, 50 projects | Chat and project lists, new chats | 716 | 37 ms | 112 ms | 33% | 0.48 |
| homebeats | 300 songs | Albums, search, streams, playlists | 596 | 45 ms | 95 ms | 73% | 1.23 |
| fileso | A share with 1,000 files | Folder, search, a 5 MB download | 168 | 107 ms | 922 ms | 179% | 10.72 |
| networthdb | 2,000 transactions | Transactions, dashboard, new entries | 357 | 88 ms | 133 ms | 51% | 1.47 |
| inkspace | A folder with 500 documents | Folder, search, downloads | 357 | 86 ms | 182 ms | 180% | 5.22 |
| morpheus | 365 nights with readings | A month of nights, trends, new nights | 23 | 1.3 s | 2.1 s | 129% | 56.73 |
| fairshare | 1,000 expenses | Expenses, balances, activity (no writes) | 585 | 54 ms | 71 ms | 88% | 1.55 |
| neighborhood | 200 posts | Posts, directory, new posts | 1,140 | 25 ms | 57 ms | 55% | 0.5 |
| indifit | 500 products | Products, search, a product (no writes) | 290 | 115 ms | 163 ms | 21% | 0.73 |
| scambuster | No database | Guidance, new reports with a phone screenshot | 112 | 331 ms | 1.6 s | 190% | 17.46 |
| arke | No database | Password encryption of messages | 3 | 9.0 s | 9.8 s | 195% | 588.92 |
| proton-pack | No Proton account | Status only | 21,986 | 1 ms | 3 ms | 161% | 0.07 |
| template-rust-init | Empty | Health check with a database query | 6,037 | 5 ms | 8 ms | 89% | 0.15 |

## Linux Desktop Apps

At the first screen, with nothing open and no graphics card.

| App | Memory MB | Own process MB | CPU % | Window after | Package MB | Installed MB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| arke | 359 | 94 | 0.1 | 270 ms | 5.9 | 12.3 |
| copilot | 329 | 101 | 0.0 | 200 ms | 12.1 | 26.4 |
| habits | 324 | 89 | 0.1 | 260 ms | 3.0 | 6.3 |
| homebeats | 333 | 92 | 0.2 | 180 ms | 6.1 | 11.4 |
| inkspace | 306 | 88 | 0.0 | 200 ms | 3.1 | 7.0 |
| milestones | 353 | 89 | 0.1 | 200 ms | 5.8 | 9.0 |
| networthdb | 324 | 97 | 1.3 | 200 ms | 14.6 | 32.1 |
| palladium | 327 | 91 | 0.1 | 260 ms | 7.1 | 28.0 |
| rolodex | 318 | 94 | 0.0 | 160 ms | 4.8 | 10.6 |
| sshable | 348 | 83 | 0.7 | 410 ms | 3.7 | 8.5 |
| taskies | 362 | 102 | 0.3 | 280 ms | 9.2 | 16.2 |
| ztnet | 312 | 98 | 0.1 | 300 ms | 5.0 | 12.9 |

## Agents and MCP Servers

While waiting for work.

| Program | Memory MB | Own data MB | CPU % | Threads | Program size MB |
| --- | ---: | ---: | ---: | ---: | ---: |
| fairshare-mcp | 5.7 | 0.7 | 0.0 | 6 | 10.0 |
| headquarter-agent | 2.8 | 0.4 | 0.02 | 1 | 3.0 |
| headquarter-mcp | 3.2 | 0.4 | 0.0 | 1 | 7.6 |
| networthdb-mcp | 3.3 | 0.6 | 0.0 | 2 | 6.2 |
| taskies-mcp | 4.2 | 0.5 | 0.0 | 1 | 14.3 |

## Versions

taskies 7dc529b, milestones c804712, habits 12edb95, headquarter d389edb, chisel 87cd848, rolodex ca1b7cd, copilot 51f1582, homebeats f710061, fileso bee584b, networthdb b3534a4, inkspace 210df50, morpheus 7a7727b, fairshare 44220b2, neighborhood 775089e, indifit cf52783, scambuster 4346fe0, arke 89407ea, proton-pack b68cb75, template-rust-init afe79d6
