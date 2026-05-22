# Tenzen

> O sistema de controle de versão que o Git deveria ser.

Tenzen é um VCS distribuído escrito em Rust que mantém a genialidade do modelo do Git, conversa com repositórios Git existentes, e conserta as dores históricas: CLI confusa, ausência de undo universal, conflitos tratados como estado quebrado, arquivos grandes via gambiarra, SHA-1 legado e submódulos odiados.

O binário se chama `tz`.

```
$ tz --version
tz 0.0.1

$ tz status
On branch main
Nothing to commit, working tree clean.
```

[![Build](https://img.shields.io/badge/build-passing-brightgreen)](#)
[![Tests](https://img.shields.io/badge/tests-405%20passing-brightgreen)](#)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#licença)
[![Rust](https://img.shields.io/badge/rust-1.93%2B-orange)](#instalação-no-ubuntu)

---

## Índice

1. [O que é o Tenzen](#o-que-é-o-tenzen)
2. [Para que serve](#para-que-serve)
3. [Princípios de design](#princípios-de-design)
4. [Quick start](#quick-start)
5. [Instalação no Ubuntu](#instalação-no-ubuntu)
6. [Comandos essenciais](#comandos-essenciais)
7. [Exemplos práticos](#exemplos-práticos)
8. [A interface visual (TUI)](#a-interface-visual-tui)
9. [Arquitetura](#arquitetura)
10. [Compatibilidade com Git](#compatibilidade-com-git)
11. [Tenzen vs Git — tabela rápida](#tenzen-vs-git--tabela-rápida)
12. [Status do projeto](#status-do-projeto)
13. [Como contribuir](#como-contribuir)
14. [Licença](#licença)

---

## O que é o Tenzen

Tenzen é uma **reinterpretação moderna do Git**. Não é um clone; é uma proposta de "como seria um VCS distribuído se fosse desenhado hoje, sabendo o que sabemos depois de duas décadas de Git".

Três promessas práticas:

- **É compatível com Git**: lê e escreve objetos Git de verdade (commits, trees, blobs, refs). Você pode `tz clone` um repositório Git, mexer com `tz`, e depois alguém clonar o mesmo repo com `git` e continuar trabalhando. Por baixo, usamos a [crate `gix`](https://github.com/Byron/gitoxide) (gitoxide) para falar a língua do Git.
- **Conserta o que dói no Git**: undo universal nativo, CLI sem ambiguidade, conflitos como objetos versionados, arquivos grandes embutidos no núcleo, SHA-256 por padrão, assinatura sem ritual de GPG, dependências sem submódulos, e uma TUI rica para diff/histórico/conflitos.
- **É rápido e seguro**: Rust idiomático, `#![forbid(unsafe_code)]` em todos os crates, paralelismo com `rayon` onde faz sentido. Sem custo de memória/segurança comparado a um VCS em C.

Hoje o projeto contempla as Fases 0 a 9 do roteiro original em [`tenzen.md`](./tenzen.md): fundação, modelo de objetos, branches, undo universal, merge com conflitos de primeira classe, sync/rede, arquivos grandes, dependências, TUI completa e saída `--output json` para automação.

## Para que serve

Tenzen foi construído para três públicos:

1. **Pessoas cansadas das arestas do Git no dia a dia** — quer um `tz undo` que funcione sempre, sem precisar decifrar `reflog`. Quer uma CLI onde "trocar de branch" é `tz branch switch` e "restaurar um arquivo" é `tz file restore`, e nunca confundir `checkout` com `restore` com `switch` com `reset`.

2. **Equipes que tocam monorepos e projetos com binários grandes** — arquivos grandes (`assets/*.psd`, `videos/*.mp4`, datasets) são primeira-classe via `tz large track`, armazenados por conteúdo, sem precisar instalar Git LFS por fora. Sparse checkout e pruning de manutenção fazem parte do binário.

3. **Quem precisa de automação confiável em torno do VCS** — todo comando aceita `--output json` e devolve um envelope estruturado. Editor, CI e bots conseguem consumir resultados sem regex no stdout.

Se você apenas quer rodar `git commit -m "ok"` num repositório de scripts pessoais, Tenzen funciona — mas o Git também. O ganho aparece quando você bate em algum dos pontos acima.

## Princípios de design

Sete princípios inegociáveis (do [spec original](./tenzen.md)):

1. **Memory-safe e rápido** — Rust idiomático, sem `unsafe`. Performance comparável ao Git em C, com testes de bench em `crates/tenzen-cli/benches/vs_git.rs`.
2. **Compatibilidade Git** — leitura e escrita de objetos, refs e protocolo via `gix`/`gix-transport`.
3. **CLI legível e previsível** — verbos hierárquicos coerentes, mensagens de erro acionáveis com sugestões "did you mean…?".
4. **Undo universal e seguro** — toda operação destrutiva é reversível por design via oplog imutável.
5. **Conflitos são cidadãos de primeira classe** — nunca colocam o repo em "modo emergência"; viram objetos versionados.
6. **Tudo nativo** — arquivos grandes, monorepos e SHA-256 fazem parte do núcleo, não de plugins.
7. **Visual quando ajuda** — além da CLI, uma TUI rica para diff, histórico e resolução de conflitos.

## Quick start

```bash
# 1. Crie um repositório
mkdir meu-projeto && cd meu-projeto
tz init

# 2. Configure sua identidade (uma vez por máquina)
export TENZEN_AUTHOR_NAME="Seu Nome"
export TENZEN_AUTHOR_EMAIL="voce@exemplo.com"

# 3. Trabalhe normalmente
echo "Olá, Tenzen!" > hello.txt
tz stage hello.txt
tz commit -m "primeiro commit"

# 4. Veja onde você está
tz status
tz history

# 5. Errou? Desfaça
tz undo

# 6. Quer ver a história visualmente?
tz history --ui
```

## Instalação no Ubuntu

Tenzen ainda não tem pacote `.deb` oficial — instale a partir do código.

### Pré-requisitos

| Pacote | Para que serve | Comando |
|---|---|---|
| **rustc ≥ 1.93** | compilar o Tenzen | rustup (abaixo) |
| **git** | interop ao ler repositórios Git existentes | `sudo apt install git` |
| **openssh-client** | transporte SSH (para futuro `tz push`) | `sudo apt install openssh-client` |
| **gpg** (opcional) | assinatura GPG de commits | `sudo apt install gnupg` |
| **cosign** (opcional) | assinatura Sigstore | ver [docs do Sigstore](https://docs.sigstore.dev/system_config/installation/) |

### Passo a passo

```bash
# 1. Instale o Rust via rustup (fornece rustc, cargo, rustup)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
rustc --version   # confira: rustc 1.93+

# 2. Clone o repositório do Tenzen
git clone https://example.invalid/tenzen.git
cd tenzen

# 3. Compile e instale o binário tz em ~/.cargo/bin
cargo install --path crates/tenzen-cli

# 4. Verifique
tz --version
tz --help
```

Se `~/.cargo/bin` ainda não estiver no PATH:

```bash
echo 'export PATH="$HOME/.cargo/bin:$PATH"' >> ~/.bashrc
source ~/.bashrc
```

### Configurar identidade

Tenzen lê o nome e e-mail do autor de variáveis de ambiente **ou** do arquivo `.tenzen/config`:

```bash
# Opção A: variáveis de ambiente (recomendado em CI)
export TENZEN_AUTHOR_NAME="Daniel Freitas"
export TENZEN_AUTHOR_EMAIL="daniel@exemplo.com"

# Opção B: configuração no repo (persistente)
tz config user.name "Daniel Freitas"
tz config user.email "daniel@exemplo.com"
```

### Atualizar

```bash
cd /caminho/para/tenzen
git pull
cargo install --path crates/tenzen-cli --force
```

### Desinstalar

```bash
cargo uninstall tenzen-cli
```

## Comandos essenciais

Tabela completa do verbo → o que ele faz. Use `tz <comando> --help` para detalhes.

### Repositório

| Comando | O que faz |
|---|---|
| `tz init [dir]` | cria um repositório Tenzen em `dir` (default `.`) |
| `tz clone <url> [dir]` | clona um repositório (atualmente: `file://` ou caminho local) |

### Trabalho diário

| Comando | O que faz |
|---|---|
| `tz status` | mostra estado da working tree e do stage |
| `tz stage <path>...` | adiciona arquivos ao stage |
| `tz unstage <path>...` | remove arquivos do stage |
| `tz commit -m "msg"` | cria um commit com o que está no stage |
| `tz diff [--staged]` | mostra diferenças (working tree, ou staged) |
| `tz file restore <path>` | restaura o conteúdo de um arquivo do HEAD |

### Branches e histórico

| Comando | O que faz |
|---|---|
| `tz branch list` | lista branches locais |
| `tz branch create <nome>` | cria branch a partir do HEAD |
| `tz branch switch <nome>` | troca para outra branch |
| `tz branch delete <nome>` | apaga branch local |
| `tz history` | mostra o histórico (`--ui` abre o grafo na TUI) |
| `tz merge <branch>` | mescla outra branch na atual |

### Rede

| Comando | O que faz |
|---|---|
| `tz sync [--remote=origin]` | fetch + fast-forward com o remoto |
| `tz sync --fetch-only` | só baixa as refs sem integrar |

### Desfazer / oplog

| Comando | O que faz |
|---|---|
| `tz undo` | desfaz a última operação |
| `tz redo` | refaz a última operação desfeita |
| `tz oplog` | lista o log de operações (`--ui` para a tela visual) |
| `tz restore <op-id>` | salta o repo para o estado de uma operação específica |

### Conflitos

| Comando | O que faz |
|---|---|
| `tz conflicts` | lista os conflitos pendentes |
| `tz resolve <path>` | marca um arquivo como resolvido após edição |
| `tz resolve --tool tui <path>` | abre o resolvedor visual de 3 vias |

### Arquivos grandes e monorepo

| Comando | O que faz |
|---|---|
| `tz large track "padrao/**/*.psd"` | marca padrões como large-files |
| `tz large list` | lista padrões registrados |
| `tz large status` | mostra quantos objetos grandes existem localmente |
| `tz sparse set "src/**"` | filtra working tree por padrões sparse |
| `tz sparse list` | mostra padrões sparse ativos |
| `tz sparse clear` | desativa sparse |
| `tz maintenance` | roda manutenção (prune de objetos não-alcançáveis) |

### Avançado

| Comando | O que faz |
|---|---|
| `tz dependency add <path> <url> --ref <ref>` | adiciona dependência versionada (substitui submódulos) |
| `tz dependency update` | move dependências pinadas em branch para o tip atual |
| `tz dependency lock` | regenera `tenzen.lock` determinístico |
| `tz config <chave> [valor]` | lê ou escreve configuração do repo |
| `tz config signing on` | liga assinatura automática nos commits (atualmente SSH) |
| `tz ui` | abre o menu principal da TUI |

### Saída para automação

Toda invocação aceita `--output json` (flag global):

```bash
tz status --output json | jq '.data.staged'
tz history --output json | jq '.data.entries[0].oid'
tz commit -m "ok" --output json | jq '.data.oid'
```

Envelope de sucesso:
```json
{"command":"tz status","ok":true,"data": {...}}
```

Envelope de erro:
```json
{"ok":false,"error":{"code":"tenzen::cli::missing_identity","help":"...","suggestion":null}}
```

## Exemplos práticos

### 1. Fluxo solo: init → write → stage → commit → undo

```bash
mkdir laboratorio && cd laboratorio
tz init

echo "# Lab"          > README.md
echo "hello\n"        > hello.txt
tz stage README.md hello.txt
tz status
# Staged:
#   + README.md
#   + hello.txt

tz commit -m "estrutura inicial"
# [main 3f2a1b9] estrutura inicial

# Errei o nome. Desfazer (mantendo working tree).
tz undo
# Reverted commit ...

# tz history mostra que o commit sumiu, mas tz oplog mantém rastro
tz oplog
```

### 2. Branches paralelas + merge com conflito + resolvedor visual

```bash
# Começa do main
echo "linha A do main" > arquivo.txt
tz stage arquivo.txt && tz commit -m "main: linha A"

# Cria branch feature
tz branch create feature
tz branch switch feature
echo "linha A modificada por feature" > arquivo.txt
tz stage arquivo.txt && tz commit -m "feature: muda linha A"

# Volta pro main e diverge
tz branch switch main
echo "linha A modificada por main" > arquivo.txt
tz stage arquivo.txt && tz commit -m "main: muda linha A"

# Tentar merge → conflito
tz merge feature
# warning: 1 file(s) had conflicts

tz conflicts
# arquivo.txt: ours/theirs/base hunks pendentes

# Abre o resolvedor visual de 3 vias
tz resolve --tool tui arquivo.txt
# Use o/t/b para escolher ours/theirs/base por hunk; Enter salva
```

### 3. Histórico e oplog visuais

```bash
# Grafo de commits com cores e detalhes
tz history --ui
# Navegue com j/k; veja arquivos alterados no painel à direita
# / abre busca; q sai

# Linha do tempo de operações com preview de undo/restore
tz oplog --ui
# u desfaz a op selecionada; Shift+R refaz; Enter restaura o repo àquele ponto
```

### 4. Rastrear arquivos grandes

```bash
# Marca o padrão como large
tz large track "assets/**/*.psd" "videos/**/*.mp4"

# Adicione um arquivo grande
mkdir -p assets
dd if=/dev/urandom of=assets/textura.psd bs=1M count=50

tz stage assets/textura.psd
tz commit -m "adiciona textura"

# O blob real foi para .tenzen/large-objects/<hash>
# A árvore commitada referencia um pointer-blob de ~200 bytes
tz large status
# tracked patterns: 2
# local large objects: 1
# local large bytes:   52428800
```

### 5. Sparse checkout para monorepos

```bash
# Em um repo grande, mantenha apenas a subárvore que interessa
tz sparse set "src/**" "tests/**"

# Só esses caminhos materializam na working tree.
# tz status ignora o restante. tz sparse clear restaura tudo.
```

### 6. Assinatura de commits (SSH, GPG ou Sigstore)

```bash
# Padrão: SSH usando ~/.ssh/id_ed25519
tz config signing on
tz config signing on --backend ssh

# GPG via gpg do sistema (use --backend gpg + key_id no .tenzen/config)
tz config signing on --backend gpg

# Sigstore via `gitsign` (preferido) ou `cosign sign-blob`
tz config signing on --backend sigstore

# Todo commit subsequente carrega um cabeçalho gpgsig com a assinatura
tz commit -m "commit assinado"

# Verificável com ssh-keygen -Y verify (SSH), gpg --verify (GPG),
# ou cosign verify-blob (Sigstore).
```

### 7. Dependências versionadas (substituem submódulos)

```bash
# Adiciona uma dep pinada num branch ou OID
tz dependency add libs/parser /caminho/para/parser-repo --ref main

# Atualiza deps pinadas em branch
tz dependency update

# Regera o lockfile determinístico
tz dependency lock
cat tenzen.lock
# [libs.parser]
# url = "..."
# ref = "main"
# resolved_commit = "abc123..."
```

### 8. Automação com `--output json` + `jq`

```bash
# Pegar OID do HEAD via JSON
HEAD_OID=$(tz history --output json | jq -r '.data.entries[0].oid')
echo "HEAD = $HEAD_OID"

# Pegar lista de staged files
tz status --output json | jq -r '.data.staged[].path'

# Detectar conflitos em script
if tz conflicts --output json | jq -e '.data.conflicts | length > 0' >/dev/null; then
  echo "Há conflitos pendentes. Resolva antes de prosseguir."
  exit 1
fi
```

## A interface visual (TUI)

Tenzen embarca uma TUI rica feita com [ratatui](https://github.com/ratatui-org/ratatui). São cinco telas, cada uma acessível por `tz <comando> --ui` ou via menu `tz ui`:

```
┌─ Tenzen UI ─────────────────────────────────────────────────────┐
│  1. Diff viewer      (split + unificado, syntax + word-diff)    │
│  2. History          (grafo Unicode com lanes coloridas)        │
│  3. Conflict resolve (3 vias: base / ours / theirs)             │
│  4. Status interativo (stage/unstage por arquivo e por hunk)    │
│  5. Operation log    (linha do tempo com preview de undo)       │
│                                                                 │
│  ? ajuda    q sair                                              │
└─────────────────────────────────────────────────────────────────┘
```

### Atalhos globais

| Tecla | Ação |
|---|---|
| `?` | abre/fecha a ajuda contextual |
| `q` / `Esc` | sai da tela atual |
| `j` / `k` | navega para baixo / cima |
| `g` / `G` | primeiro / último item |
| `/` | abre busca (onde aplicável) |

Atalhos específicos por tela aparecem no rodapé e no overlay `?`.

### Diff viewer (`tz diff --ui`)

- Modos split (lado-a-lado) e unificado, alternáveis com `S`.
- Syntax highlighting via `syntect` para várias linguagens.
- Word-level diff (diferenças marcadas por token, não só por linha).
- Navegação por hunk (`n`/`p`), troca de arquivo (`Tab`).

### History / grafo (`tz history --ui`)

- Grafo de commits em Unicode com até seis cores de lane.
- Painel de detalhes do commit selecionado com lista de arquivos alterados.
- Busca por mensagem (`/`).

### Resolvedor de conflitos (`tz resolve --tool tui <path>`)

- Visão de três colunas (base / ours / theirs).
- Atalhos `o`, `t`, `b` para escolher o lado por hunk.
- Preview do resultado antes de salvar.

### Status interativo (`tz status --ui`)

- Lista de arquivos staged / modified / untracked.
- `s` faz stage, `u` faz unstage do arquivo focado.
- `Enter` abre a visão por-hunk; `Space` toggla o hunk.

### Operation log visual (`tz oplog --ui`)

- Linha do tempo das operações com painel de detalhes.
- `u` desfaz a operação selecionada; `Shift+R` refaz; `Enter` restaura o repo àquele ponto.
- Confirmação modal antes de aplicar qualquer mudança.

## Arquitetura

Tenzen é um workspace Cargo com sete crates. O coração é `tenzen-core`; CLI e TUI consomem dele.

```
tenzen/
├── Cargo.toml                    # workspace
└── crates/
    ├── tenzen-core/              # modelo de objetos, refs, índice, Repository
    ├── tenzen-storage/           # backend de armazenamento (loose objects, large-store)
    ├── tenzen-oplog/             # log de operações, undo/redo/restore
    ├── tenzen-diff/              # engine de diff/merge (Myers/Histogram)
    ├── tenzen-net/               # protocolo de sync compatível com Git
    ├── tenzen-cli/               # binário `tz`
    └── tenzen-tui/               # interface visual (ratatui)
```

| Crate | Responsabilidade |
|---|---|
| **tenzen-core** | `Repository`, modelo de objetos SHA-256 (`Blob`/`Tree`/`Commit`), `Index`, `RefStore`, signing, dependências, política de large/sparse. **NÃO** depende de CLI nem TUI. |
| **tenzen-storage** | Crate fina; o armazenamento real vive em `tenzen-core` (objeto store, large store). |
| **tenzen-oplog** | `OpKind`, `Oplog`, snapshots (`RefSnapshot`). Append-only JSONL em `.tenzen/oplog/`. |
| **tenzen-diff** | Diff de blob (`imara-diff`), 3-way merge, marcadores de conflito. |
| **tenzen-net** | Clone, fetch, sync via `gix`. Tradução SHA-1↔SHA-256 em `.tenzen/git-map.json`. |
| **tenzen-cli** | Subcomandos `tz`, parsing via `clap`, saída texto/JSON, sugestões "did you mean…?". |
| **tenzen-tui** | Cinco telas com `ratatui`, syntax highlight (`syntect`), word-diff, grafo de commits. |

### API pública para integradores

Toda funcionalidade essencial é exposta via API Rust de `tenzen-core`:

```rust
use tenzen_core::{Identity, Repository};

let repo = Repository::init("/tmp/exemplo")?;
let identity = Identity::resolve(repo.root())?;
std::fs::write(repo.root().join("a.txt"), b"hello\n")?;
repo.stage(&[repo.root().join("a.txt").as_path()])?;
let status = repo.status()?;
let oid = repo.commit("primeiro commit", &identity)?;
```

Veja a documentação completa em `cargo doc --no-deps -p tenzen-core --open`.

### Layout de `.tenzen/`

```
.tenzen/
├── HEAD                          # ref simbólica ou OID detached
├── config                        # configuração do repo
├── index                         # staging area (JSON)
├── objects/                      # loose objects (SHA-256, sem packfiles ainda)
├── large-objects/                # blobs grandes content-addressed
├── refs/
│   ├── heads/                    # branches locais
│   └── remotes/origin/           # remote-tracking refs
├── oplog/
│   ├── log.jsonl                 # append-only operation log
│   └── state.json                # ativo + redo queue
├── large.toml                    # padrões glob para large-files
├── dependencies.toml             # manifest de dependências
└── git-map.json                  # cache de tradução SHA-1↔SHA-256
```

## Compatibilidade com Git

Tenzen lê e escreve formatos Git via `gix`. Você pode:

- **Clonar repositórios Git** com `tz clone <url>` (atualmente: `file://` ou caminhos locais; HTTP/SSH estão na roadmap).
- **Trabalhar no mesmo repo com `tz` e `git`** alternadamente. Tenzen detecta repositórios `.git` e oferece operações de leitura mesmo sem `.tenzen/` próprio.
- **Compartilhar histórico** com colegas usando Git tradicional — eles veem commits, branches e mensagens normais.

O que muda na fronteira:
- **Hashing**: Tenzen guarda objetos novos como SHA-256 e mantém um mapa SHA-1↔SHA-256 em `.tenzen/git-map.json`. Objetos Git lidos são traduzidos automaticamente.
- **Assinatura**: Tenzen usa cabeçalho `gpgsig` no commit, em formato SSH (Ed25519) por padrão. Git tolera esse cabeçalho na leitura.
- **Hooks**: Tenzen ainda não roda os hooks de `.git/hooks/`. Hooks específicos do Tenzen em `.tenzen/hooks/` estão na roadmap.

## Tenzen vs Git — tabela rápida

| Recurso | Git | Tenzen |
|---|---|---|
| Undo universal | `reflog` (manual, propenso a erro) | `tz undo` / `tz oplog` (sempre) |
| Conflitos | "estado quebrado", repo travado | objetos versionados, commit permitido |
| Arquivos grandes | plugin externo (LFS) | nativo (`tz large track`) |
| Sparse checkout | `--filter=blob:none` + manual | `tz sparse set` (caminho único) |
| Hash padrão | SHA-1 (SHA-256 experimental) | SHA-256 (com SHA-1 interop) |
| Assinatura | `gpg.signingKey`, configuração complexa | `tz config signing on` |
| Submódulos | submodules (notoriamente frágeis) | `tz dependency` com lockfile determinístico |
| Saída para automação | `--porcelain` (inconsistente entre comandos) | `--output json` universal |
| Resolvedor de conflitos | edição manual + `git add` | TUI de 3 vias com hunk-picking |
| Histórico visual | `--graph` em ASCII | TUI com cores, busca, painel de detalhes |
| CLI | `checkout` faz cinco coisas | um verbo = uma intenção |

## Status do projeto

Versão atual: **0.0.1**.

| Fase | Escopo | Status |
|---|---|---|
| 0 | Fundação (workspace, CI, esqueleto) | ✅ |
| 1 | Core mínimo (`init`, objetos, índice, `commit`) | ✅ |
| 2 | Branches e histórico (`branch`, `history`, `diff`) | ✅ |
| 3 | Undo universal (`undo`, `redo`, `oplog`, `restore`) | ✅ |
| 4 | Merge e conflitos de primeira classe | ✅ |
| 5 | Sync/rede (clone, sync, remote-tracking) | ✅ (local; HTTP/SSH na roadmap) |
| 6 | Arquivos grandes + monorepo | ✅ (`large track`, `sparse`, `maintenance`) |
| 7 | SHA-256 + assinaturas + dependências | ✅ (SSH/Ed25519, GPG, Sigstore) |
| 8 | TUI completa (5 telas) | ✅ |
| 9 | Polimento (JSON, sugestões, docs, bench) | ✅ |

### Limitações conhecidas (roadmap)

Itens em aberto, documentados honestamente. Veja [`tenzen.md`](./tenzen.md) para o spec original e o plano de execução.

- **Transportes HTTP/HTTPS/SSH**: hoje `tz clone` e `tz sync` operam só com URLs locais (`file://` ou caminhos). Conexão a GitHub/GitLab reais está planejada via `gix-transport`.
- **`tz push`**: o sync atualmente é unidirecional (fetch + fast-forward). Push está planejado.
- **`tz sync` com divergência**: atualmente só fast-forward; estratégias `--rebase`/`--merge` estão planejadas.
- **Partial clone / blobs sob demanda**: clone hoje puxa todos os objetos alcançáveis.
- **Auto-detecção de repos grandes**: sparse e partial precisam ser ativados manualmente; auto-detecção por tamanho está planejada.
- **Manutenção em segundo plano**: `tz maintenance` existe como comando síncrono; auto-gc oportunístico estilo `git gc --auto` está planejado.
- **Auto-rebase de descendentes (Jujutsu-style)**: rewrites de commits ainda não rebaseiam descendentes automaticamente.
- _(removido — Signing GPG e Sigstore agora disponíveis via `tz config signing on --backend <ssh|gpg|sigstore>`.)_
- _(removido — TUI agora tem tema claro (`Theme::light`), toggle `Ctrl+T` e edição inline com a tecla `e` no resolvedor.)_
- _(removido — Snapshots `insta` ativos em `crates/tenzen-cli/tests/phase14_snapshots.rs`.)_

### Qualidade

- 405 testes verdes, 0 falhas, 0 ignorados (`cargo test --workspace`).
- `cargo clippy --workspace --all-targets -- -D warnings` limpo.
- `#![forbid(unsafe_code)]` em todos os crates (uma exceção documentada em teste).
- Documentação pública em `tenzen-core` (`cargo doc -p tenzen-core --open`).
- Benchmarks vs Git em `crates/tenzen-cli/benches/vs_git.rs` (`cargo bench -p tenzen-cli`).

## Como contribuir

```bash
# Setup
git clone https://example.invalid/tenzen.git
cd tenzen

# Build + testes + lint
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check

# Benchmarks (compara com git instalado no sistema)
cargo bench -p tenzen-cli --bench vs_git
```

Convenções:
- Branch `main` é o tronco; PRs sempre rebaseados antes de mesclar.
- Commits no formato `feat:`, `fix:`, `docs:`, `refactor:`, `test:` (Conventional Commits).
- Cada PR mantém `cargo clippy -D warnings` limpo e todos os testes verdes.
- Adicione testes — preferencialmente integração via `assert_cmd` em `crates/tenzen-cli/tests/`.

Áreas com boas oportunidades de contribuição estão listadas em [limitações conhecidas](#limitações-conhecidas-roadmap) acima.

## Licença

Distribuído sob **MIT** ou **Apache-2.0**, à sua escolha.

- [MIT License](https://opensource.org/licenses/MIT)
- [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0)

A menos que você diga o contrário, qualquer contribuição submetida intencionalmente para inclusão no Tenzen, conforme definido na licença Apache-2.0, será dual-licenciada como acima, sem termos ou condições adicionais.

---

_Tenzen segue o spec em [`tenzen.md`](./tenzen.md). Bugs, ideias e críticas são bem-vindos via issues._
