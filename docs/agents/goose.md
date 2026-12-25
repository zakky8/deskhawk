---
title: DeskHawk in goose
description: How to add DeskHawk to goose as an extension over MCP or as a skill, and what is not tested.
last_modified_at: 2026-12-24
---

# DeskHawk in goose

Last updated: 2026-12-24.

**Status:** on 2026-12-24, on Ubuntu 24.04 (x86-64), goose 1.64.0 listed the skill and showed the entry below; the server was not started. **Not tested:** goose with the server running, goose on Windows or macOS, and a model using DeskHawk through it.

goose moved in 2026: its repository is now `aaif-goose/goose`, and its README says it is part of the Agentic AI Foundation at the Linux Foundation ([README](https://github.com/aaif-goose/goose#readme), read 2026-12-24).

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. goose, the command line program or the desktop app, as its [installation page](https://github.com/aaif-goose/goose/blob/main/documentation/docs/getting-started/installation.md) says (read 2026-12-24).

## The skill

goose has a shell tool and reads skills from `~/.agents/skills/`, which its documentation calls the recommended place ([skills](https://github.com/aaif-goose/goose/blob/main/documentation/docs/guides/context-engineering/using-skills.md), read 2026-12-24):

```
deskhawk skill --install agents
```

The word `agents` is new in 0.2.2. With 0.2.1, `deskhawk skill --dir ~/.agents/skills` writes the same file. `goose skills list` lists the skills goose found. For standing text goose reads `AGENTS.md` and `.goosehints` in a project, and `~/.config/goose/.goosehints` for all projects ([hints](https://github.com/aaif-goose/goose/blob/main/documentation/docs/guides/context-engineering/using-goosehints.md)). `deskhawk skill` does not edit those files.

goose runs tools without asking by default. Its documentation names the modes `approve` and `smart_approve` for asking first ([permissions](https://github.com/aaif-goose/goose/blob/main/documentation/docs/guides/managing-tools/goose-permissions.md)). Set one before you let it use a desktop.

## MCP

goose calls an MCP server an extension. For one session:

```
goose session --with-extension "deskhawk mcp"
```

To keep it, run `goose configure`, choose **Add Extension**, then **Command-line Extension**, and give `deskhawk mcp` as the command. Or add it by hand to `~/.config/goose/config.yaml`, on Windows `%APPDATA%\Block\goose\config\config.yaml` ([extensions](https://github.com/aaif-goose/goose/blob/main/documentation/docs/getting-started/using-extensions.md), [config files](https://github.com/aaif-goose/goose/blob/main/documentation/docs/guides/config-files.md), read 2026-12-24):

```yaml
extensions:
  deskhawk:
    name: DeskHawk
    cmd: deskhawk
    args: [mcp]
    enabled: true
    type: stdio
    timeout: 300
```

These lines follow the shape of the documentation's example. `goose info -v` reads these lines; goose has not started the server from them.

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

`goose info -v` shows the settings that are active. The tools of one extension are shown in `goose configure`, under **goose settings**, **Tool Permission**. The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## Where these facts come from

goose's documentation site was not read. The pages were read in the folder `documentation` of the program's repository.

Back to [all agent programs](../agents.md).
