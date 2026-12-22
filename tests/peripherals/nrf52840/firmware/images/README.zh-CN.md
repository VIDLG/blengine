# 历史 v1 镜像声明

[English](README.md) · [简体中文](README.zh-CN.md) · [夹具指南](../../README.zh-CN.md)

本目录的 v1 JSON 文件仅供历史报告查证，须保留原路径和原始字节。实机会话拒绝 v1 契约，不提供回退路径。

现役 RF 运行统一使用 `nrfix`（`embedded/nrfix-dk`）构建的纯 Rust Embassy DK 固件、固定构建 manifest 及本仓冻结的 [profiles](../profiles/)，并在物理租约内通过 `nrfix inspect`（COBS + CRC-32）在线核验已装镜像。声明和构建结果均无法证明安装状态。常规运行绝不刷写或复位 DK。
