# Changelog

All notable changes to this project are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the
project adheres to [Semantic Versioning](https://semver.org/).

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
