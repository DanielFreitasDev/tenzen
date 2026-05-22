# Changelog

Todas as mudanças relevantes do Tenzen seguem o formato [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/) e [Versionamento Semântico](https://semver.org/lang/pt-BR/).

## [Unreleased] — auditoria Codex

### Changed

- Documentação ajustada para deixar claro que o projeto é um protótipo funcional focado em Ubuntu Linux, não um VCS pronto para produção.
- README passou a marcar como stubs explícitos `tz file restore`, `tz commit undo` e `tz commit --all`.
- Documentação de compatibilidade Git corrigida: Tenzen usa `gix` e traduz objetos para `.tenzen`, mas ainda não é compatível de forma completa com escrita direta em repositórios `.git`.

### Fixed

- `tz maintenance` agora preserva objetos referenciados por snapshots do oplog antes de podar objetos soltos, evitando quebra posterior de `tz restore`/`tz redo`.
- Teste de detecção de ferramenta Sigstore deixou de alterar `PATH` globalmente, removendo uma corrida entre testes paralelos.

## [0.1.0] — 2026-05-22

Primeiro release com implementação inicial de partes das Fases 0–9 do spec ([`tenzen.md`](./tenzen.md)).

### Added

- **Fundação** (Fase 0): workspace Cargo com 7 crates (`tenzen-core`, `tenzen-storage`, `tenzen-oplog`, `tenzen-diff`, `tenzen-net`, `tenzen-cli`, `tenzen-tui`), CI em GitHub Actions, mensagens de erro via `miette`.
- **Core mínimo** (Fase 1): `tz init`, modelo de objetos SHA-256 (`Blob`/`Tree`/`Commit`), índice/staging, `tz stage`, `tz unstage`, `tz status`, `tz commit`. Interop de leitura de repositórios Git via `gix`.
- **Branches e histórico** (Fase 2): `tz branch list/create/switch/delete`, `tz history`, `tz diff` via `imara-diff`. `tz file restore` ainda é stub.
- **Undo universal** (Fase 3): oplog append-only em `.tenzen/oplog/log.jsonl`, snapshots de refs+index, `tz undo`/`tz redo`/`tz oplog`/`tz restore`.
- **Merge e conflitos de primeira classe** (Fase 4): `tz merge`, conflitos como objetos versionados no índice (`ConflictEntry`), `tz commit` permite commitar com conflitos pendentes (trailer `Tenzen-Conflicts:`), `tz conflicts`/`tz resolve`.
- **Sync/rede** (Fase 5): `tz clone`/`tz sync`/remote-tracking refs com tradução SHA-1↔SHA-256 em `.tenzen/git-map.json`. URLs `file://` e caminhos locais são o fluxo coberto por testes; HTTP/SSH são experimentais.
- **Arquivos grandes e monorepo** (Fase 6): `tz large track/list/status`, large-store em `.tenzen/large-objects/` content-addressed, `tz sparse set/list/clear`, `tz maintenance` (prune síncrono).
- **SHA-256, assinaturas, dependências** (Fase 7): hashing SHA-256 nativo; assinatura SSH via `ssh-key` com cabeçalho `gpgsig`; `tz dependency add/update/lock` com `tenzen.lock` determinístico.
- **TUI completa** (Fase 8): cinco telas (`diff`, `history`, `conflicts`, `status`, `oplog`) + launcher (`tz ui`), grafo de commits em Unicode, word-level diff, syntax highlighting via `syntect`.
- **Polimento** (Fase 9): saída global `--output json`, sugestões "did you mean…?" via distância Levenshtein, benchmarks vs Git em `crates/tenzen-cli/benches/vs_git.rs`, documentação pública em `tenzen-core`.

### Milestone C — Signing trifásico

- **Trait `Signer`** em `tenzen-core::signing` com três implementações: `SshSigner` (in-process via `ssh-key`), `GpgSigner` (spawn `gpg --detach-sign --armor`), `SigstoreSigner` (spawn `gitsign` ou `cosign sign-blob`).
- **Enum `SigningBackend`** (`ssh`/`gpg`/`sigstore`) em `SigningConfig`, com campos opcionais `key_id` (GPG) e `identity` (Sigstore).
- **`tz config signing on --backend <ssh|gpg|sigstore>`** persistido em `.tenzen/config`.
- **Detecção automática** de `gitsign` vs `cosign` no PATH na construção do `SigstoreSigner`, com erro acionável quando nenhum dos dois existe.
- **`make_signer(&config)`** centralizado em `Repository::commit()` substituindo a chamada hard-coded a SSH.

### Milestone E — TUI polida

- **Tema claro** (`Theme::light()`) com paleta otimizada para fundos brancos.
- **Toggle de tema com `Ctrl+T`** em todas as telas (rotação Auto → Dark → Light → Auto), persistido em `.tenzen/config` `[ui] theme`.
- **Variável de ambiente `TENZEN_THEME`** sobrepõe a preferência do repo.
- **Edição inline no resolvedor de conflitos**: tecla `e` abre `LineEditor` multi-linha pré-preenchido com o resultado atual do hunk; `Esc` confirma, `Ctrl+C` cancela.
- Nova variante `Pick::Edited(Vec<String>)` em `ConflictApp` integrada ao `assemble_text` final.
- Novo widget `widgets/line_editor.rs` reutilizável (cursor multi-linha, navegação por setas/Home/End, Ctrl+A/E/K).

### Milestone F — Qualidade

- **Snapshots `insta`** em `crates/tenzen-cli/tests/phase14_snapshots.rs` para `tz status`, `tz oplog`, `tz diff` (com redactions deterministicas de OIDs e timestamps).
- **Bump de versão** para 0.1.0 em todos os crates do workspace.
- **CHANGELOG.md** introduzido.

### Milestone G — README

- README.md completo em português (~650 linhas): o que é, para que serve, instalação no Ubuntu, comandos essenciais, exemplos práticos copy-paste, descrição da TUI, arquitetura, compatibilidade Git, tabela vs Git, status e contribuição.

### Qualidade da release

- Suíte de testes em todo o workspace (`cargo test --workspace --all-features`).
- **`cargo clippy --workspace --all-targets -- -D warnings`** limpo.
- **`#![forbid(unsafe_code)]`** em todos os crates (uma exceção documentada em teste do `tenzen-core`).
- **Compatível com Rust 1.93+**.

### Limitações conhecidas (roadmap para 0.2.0+)

- Transportes HTTP/HTTPS/SSH no `tz clone` e `tz sync` (atualmente só `file://`).
- `tz push` — sync ainda é unidirecional.
- `tz sync` com divergência (atualmente só fast-forward; `--rebase`/`--merge` planejados).
- Partial clone / blobs sob demanda; auto-detecção de repos grandes.
- Manutenção em background (auto-gc oportunístico planejado).
- Auto-rebase de descendentes em estilo Jujutsu (`change-id` + evolução).
