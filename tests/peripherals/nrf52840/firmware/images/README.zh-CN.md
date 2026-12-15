# 历史 v1 镜像声明

[English](README.md) · [简体中文](README.zh-CN.md) · [夹具指南](../../README.zh-CN.md)

本目录的 v1 JSON 文件仅供历史报告查证，须保留原路径和原始字节。实机会话拒绝 v1 契约，不提供回退路径。

统一的 15 项能力 A/B v2 镜像声明只在 `nrftest/firmware/images/` 维护。BLEngine 通过[固定版本的 `nrftest` wheel](../../../README.zh-CN.md)（`nrftest.resources.image_path`）使用它们，本地保留冻结的 [profiles](../profiles/) 和 [contracts](../contracts/)。

每次 RF 会话都须在物理租约内通过 BTP 核验已装镜像。声明和构建结果均无法证明安装状态。常规运行绝不刷写或复位 DK。
