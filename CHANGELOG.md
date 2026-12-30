# Changelog

All notable changes to this project are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the
project adheres to [Semantic Versioning](https://semver.org/).

## [0.9.0](https://github.com/OpusProjects/libs/compare/v0.8.0...v0.9.0) (2026-12-30)


### Added

* add ascender-rs, a client of the Ascender and AWX API ([#32](https://github.com/OpusProjects/libs/issues/32)) ([4497b46](https://github.com/OpusProjects/libs/commit/4497b4672a4cebadb5928c748abb53f76b0e0e05))
* add cron-rs, cron schedules and their next times ([#28](https://github.com/OpusProjects/libs/issues/28)) ([8f5e2da](https://github.com/OpusProjects/libs/commit/8f5e2da17a60552615a1da6ffbde114c50ba9ee9))
* add postgres-rs, a checked connection and a single instance ([#31](https://github.com/OpusProjects/libs/issues/31)) ([b5b68e6](https://github.com/OpusProjects/libs/commit/b5b68e60085c4790e81a4df81dbe2da9d562383d))
* add redact-rs, hiding secrets in text and streams ([#30](https://github.com/OpusProjects/libs/issues/30)) ([7b1bc02](https://github.com/OpusProjects/libs/commit/7b1bc02392fda8978b13e5b0d3fe1fd20f3aa7d7))
* add rrule-rs, recurrence rules and their next times ([#29](https://github.com/OpusProjects/libs/issues/29)) ([5b27b35](https://github.com/OpusProjects/libs/commit/5b27b35758b1e31eaf1cc8dcd11fc03627d8c81b))
* add ssh-rs, commands and jobs on other hosts over SSH ([#27](https://github.com/OpusProjects/libs/issues/27)) ([c3eec42](https://github.com/OpusProjects/libs/commit/c3eec420785330e97fac820d67b7f908f4411b6b))

## [0.8.0](https://github.com/OpusProjects/libs/compare/v0.7.0...v0.8.0) (2026-12-28)


### ⚠ BREAKING CHANGES

* let the delete button of a browsable page reach its route ([#25](https://github.com/OpusProjects/libs/issues/25))

### Fixed

* let the delete button of a browsable page reach its route ([#25](https://github.com/OpusProjects/libs/issues/25)) ([3fe66b4](https://github.com/OpusProjects/libs/commit/3fe66b461fc8b3dc653f83ccb11b03c12400b07c))

## [0.7.0](https://github.com/OpusProjects/libs/compare/v0.6.0...v0.7.0) (2026-12-28)


### Added

* add connectors-rs, which runs the scripts of a service ([#16](https://github.com/OpusProjects/libs/issues/16)) ([0aac558](https://github.com/OpusProjects/libs/commit/0aac558d25ff940c36f1f91f818ce4c782349488))
* add metrics-rs, which counts requests and answers /metrics ([#19](https://github.com/OpusProjects/libs/issues/19)) ([ee14560](https://github.com/OpusProjects/libs/commit/ee14560fb3b929b3b955af1712b283d94a44cf29))
* add projects-rs, which pulls the git projects of a service ([#18](https://github.com/OpusProjects/libs/issues/18)) ([faad0bb](https://github.com/OpusProjects/libs/commit/faad0bb57483a6faf89c8ac83e1ea708e9bdbaf5))
* build the Python virtual environment of a project ([#20](https://github.com/OpusProjects/libs/issues/20)) ([e0eb384](https://github.com/OpusProjects/libs/commit/e0eb384910d3f27f62c66073e05331cbf0283427))
* resolve API keys and name roles in auth-rs ([#21](https://github.com/OpusProjects/libs/issues/21)) ([78bc304](https://github.com/OpusProjects/libs/commit/78bc3043083a3f6ab04084707f10bf3d481422a3))
* share the router around the routes and the list of credentials ([#23](https://github.com/OpusProjects/libs/issues/23)) ([daed09a](https://github.com/OpusProjects/libs/commit/daed09a32c8b13343b3c89c57918caf65e697a57))


### Fixed

* complete a virtual environment that was cut off ([#22](https://github.com/OpusProjects/libs/issues/22)) ([e8a08e9](https://github.com/OpusProjects/libs/commit/e8a08e9511b884764648dc1eb3a3c0333c2f649f))

## [0.6.0](https://github.com/OpusProjects/libs/compare/v0.5.0...v0.6.0) (2026-12-27)


### Added

* add logs-rs, which writes the log as text or as JSON ([#14](https://github.com/OpusProjects/libs/issues/14)) ([c34583c](https://github.com/OpusProjects/libs/commit/c34583cadc9872dce6f9902de464f6fc81f0bcba))

## [0.5.0](https://github.com/OpusProjects/libs/compare/v0.4.0...v0.5.0) (2026-12-25)


### ⚠ BREAKING CHANGES

* web_rs::config moved to the new crate. A service adds config-rs to its Cargo.toml and imports config_rs instead; DeltaInfo is now SectionDelta, with the same JSON.

### Added

* add config-rs, which reads, checks, reloads and serves the configuration folder ([#11](https://github.com/OpusProjects/libs/issues/11)) ([9438a8c](https://github.com/OpusProjects/libs/commit/9438a8ccff342c75311b8b5e37b6d32917a456b9))
* add http-rs, which describes an HTTP request in YAML and sends it ([#12](https://github.com/OpusProjects/libs/issues/12)) ([49dde54](https://github.com/OpusProjects/libs/commit/49dde54de5d3a6d9ebb0f747322680b9967721d7))
* add webhooks-rs, which tells other systems what happened ([#13](https://github.com/OpusProjects/libs/issues/13)) ([5e4fa44](https://github.com/OpusProjects/libs/commit/5e4fa443734fcb90b236f8333f8e3ed9a39a7e68))
* tell how long a browser session has left, and extend it ([#9](https://github.com/OpusProjects/libs/issues/9)) ([9432376](https://github.com/OpusProjects/libs/commit/94323768d169c82cd7186dd1097c24e1f212a45b))

## [0.4.0](https://github.com/OpusProjects/libs/releases/tag/v0.4.0) (2026-12-24)


### Added

* bring the secrets, sign-in, web and git crates into one repository ([e5d7c65](https://github.com/OpusProjects/libs/commit/e5d7c651a55fbfd31790fe1fe9ac9659663472d5))

## 0.3.2 and earlier

The crates were released from three repositories: `secrets-rs` and `auth-rs` up to 0.3.0,
`web-rs` up to 0.3.2 and `git-rs` up to 0.2.1.
