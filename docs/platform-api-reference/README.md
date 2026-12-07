# Platform BLE API reference snapshots

[English](README.md) · [简体中文](README.zh-CN.md)

This directory contains focused snapshots of official platform BLE Central API documentation used as
design evidence for BLEngine's common command/event contract.

These files are references, not BLEngine's public API contract. The reviewed contract remains in
[`.plan/PLAN.md`](../../.plan/PLAN.md), and user-facing documentation is derived from that plan and
the implementation. Project-authored interpretation of platform differences, information loss, and
compatibility policy is maintained in
[`docs/research/platform/platform-abstraction-and-compatibility.md`](../research/platform/platform-abstraction-and-compatibility.md).

## Usage

```sh
pixi run just docs-update
```

`docs-update` downloads a fresh snapshot, validates UTF-8 and content hashes, atomically replaces
the generated platform directories, and writes `sources.lock.json` with source revisions, URLs,
hashes, and retrieval time. Files below the four platform subdirectories (`apple/`, `android/`,
`windows/`, `bluez/`) are generated and must not be edited by hand.

## Licensing and provenance

The snapshots remain governed by each upstream project's license, documentation terms, and
trademarks. `sources.lock.json` records provenance and the exact upstream URL for every downloaded
file; keeping a snapshot here does not relicense it under BLEngine's MIT license.
