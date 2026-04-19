# TUI Maintenance Workflow

这个仓库的 TUI 维护策略，不再直接跟着 `upstream/dev` 或 `upstream/main` 走，而是锚定官方稳定版 release tag。

## Branch Model

- `vendor/vX.Y.Z`
  - 精确镜像官方稳定版 tag，例如 `vendor/v2.4.7`
  - 只允许指向对应 upstream release commit
  - 不在这条分支上做任何手工提交
- `tui/next`
  - TUI 适配的长期集成分支
  - 每次上游发 stable release，都把它 rebase 到新的 `vendor/vX.Y.Z`
- `main`
  - 当前对外可用的稳定 TUI 分支
  - 只允许从 `tui/next` 做 `fast-forward merge`
- `wip/*`
  - 临时功能分支
  - 从 `tui/next` 切出，完成后再合回 `tui/next`

## Current Baseline

- Upstream stable release base: `v2.4.7`
- Vendor mirror branch: `vendor/v2.4.7`
- TUI integration branch: `tui/next`

## Release Upgrade Workflow

1. 拉取上游分支和 tags。
2. 找到新的稳定版 tag，例如 `v2.4.8`。
3. 创建新的 vendor 镜像分支 `vendor/v2.4.8`。
4. 在 `tui/next` 上执行 rebase，把旧 release 基底替换成新的 vendor 分支。
5. 修冲突并完成编译/实测。
6. 通过验证后，让 `main` fast-forward 到 `tui/next`。

## Commands

拉取上游：

```bash
git fetch upstream --tags
```

为新 release 建 vendor 分支：

```bash
git branch vendor/v2.4.8 v2.4.8
```

把 `tui/next` 从 `vendor/v2.4.7` 迁移到 `vendor/v2.4.8`：

```bash
git switch tui/next
git rebase --onto vendor/v2.4.8 vendor/v2.4.7 tui/next
```

验证通过后发布到 `main`：

```bash
git switch main
git merge --ff-only tui/next
```

## Helper Script

仓库内提供了一个辅助脚本：

```bash
./scripts/tui-rebase-release.sh vendor/v2.4.7 v2.4.8
```

如果省略第二个参数，脚本会自动选择当前可见的最新稳定版 tag：

```bash
./scripts/tui-rebase-release.sh vendor/v2.4.7
```

脚本只负责：

- `git fetch upstream --tags`
- 创建缺失的 `vendor/vX.Y.Z`
- 将 `tui/next` rebase 到新 vendor 基底

脚本不会替你解决冲突，也不会自动更新 `main`。`main` 只能在编译和手测通过后手工 fast-forward。

## Rules

- 不再修改旧 donor 仓库，只维护当前这个官方基线仓库。
- 不在 `vendor/*` 上提交任何 TUI 改动。
- 不直接在 `main` 上开发。
- 每个 release 升级至少做一次 `cargo build -p clash-verge-tui`。
- 如果涉及 sidecar、daemon、workspace 行为变化，额外做一次 headless smoke test。
