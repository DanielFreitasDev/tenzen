# Revisão Codex do Tenzen

## Veredito geral

Veredito: **protótipo funcional parcialmente implementado**.

Nota de aderência à spec em `tenzen.md`: **47/100**.

O projeto não é só esqueleto: compila, tem workspace organizado, 450 testes passam, CLI real, objetos SHA-256 internos, índice, refs, commits, branches, diff, merge, oplog, undo/redo, clone/fetch local via `gix`, push local, large store, sparse, dependências, signing básico, TUI e JSON. A nota não é maior porque a spec promete um VCS compatível com Git e com undo universal forte; o código ainda não entrega compatibilidade Git total, partial clone real, objetos de conflito plenamente versionados/compartilháveis, snapshots completos de working tree, packfiles, API estável, verificação de assinaturas, nem suporte automático robusto a monorepos.

Durante a revisão encontrei e corrigi um bug P0: `tz maintenance` podia podar objetos ainda referenciados por snapshots do oplog, quebrando `tz restore`/`tz redo`. Também corrigi uma corrida em teste que alterava `PATH` global e deixei README/help mais honestos.

## Escopo de plataforma

Avaliação feita com Ubuntu Linux como plataforma principal. O código usa `#![forbid(unsafe_code)]`, permissões Unix para executáveis, symlink handling por `symlink_metadata`, e testes rodam em ambiente Linux.

Windows/macOS: **não suportado ainda / experimental**. Existem pequenos `cfg(windows)` em signing, mas não há cobertura dedicada. Não penalizei fortemente o projeto por isso; documentei como futuro.

## O que está funcionando

- Build/checks no Ubuntu: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace --all-features` e `cargo check --workspace --all-features` passam.
- CLI básica: `tz init`, `status`, `stage`, `unstage`, `commit`, `branch list/create/switch/delete`, `history`, `diff`, `merge`, `conflicts`, `resolve`, `undo`, `redo`, `oplog`, `restore`, `large`, `sparse`, `maintenance`, `dependency`, `config signing`, `clone`, `sync`, `push` existem e têm handlers.
- Testes: 450 testes passaram, incluindo integração CLI por fases, snapshots `insta`, TUI unitária e doctest de `tenzen-core`.
- Git local: `tz clone /path/to/git-repo clone` funcionou em teste manual e há testes de clone/fetch/sync/push com repositórios locais.
- JSON: `tz --output json status`, `stage`, `commit`, `branch list`, `diff`, `oplog` e erros têm envelopes testados.
- Oplog: stage/commit/branch/merge/resolve/large/sparse/maintenance/dependency registram operações em fluxos testados.
- Large store: staging de arquivos por padrão/tamanho usa streaming para `.tenzen/large-objects`.
- TUI: há telas e testes de eventos/rendering para diff, history, conflicts, status e oplog.

## O que está parcial

- Undo/redo: funciona em fluxos testados, mas snapshots guardam refs/index/config/políticas, não uma cópia completa e segura da working tree.
- Conflitos: existem `ConflictEntry`, marcadores e commit com conflitos, mas isso não é ainda um modelo completo de "conflito como objeto versionado compartilhável".
- Git: `gix` é usado, mas Tenzen traduz para `.tenzen`; não há escrita completa em `.git`, packfiles próprios ou interoperabilidade bidirecional total.
- Network: local/`file://` coberto por testes; HTTP/SSH/git transport existem no código via `gix`, mas devem ser tratados como experimentais.
- Monorepo: há sparse manual, maintenance e heurística de large-file por contagem de objetos; não há partial clone automático real.
- Signing: SSH/GPG/Sigstore assinam, mas UX/config/verificação ainda são incompletas.
- Dependências: `add/update/lock` existe, mas `update` não re-checkouta working trees.
- API pública: existe e tem docs, mas não deve ser considerada estável/versionada.

## O que está ausente

- `tz file restore` real.
- `tz commit undo` real e `tz commit --all`.
- Compatibilidade Git total de leitura/escrita em `.git`, packfiles e uso alternado transparente com `git`.
- Partial clone e blobs sob demanda.
- Sparse checkout automático por tamanho de repo.
- Manutenção automática completa estilo `git gc --auto` com garantias de lock/recuperação.
- Verificação de assinaturas GPG/SSH/Sigstore.
- Modelo remoto de large files.
- Protocolo Tenzen próprio ou compatibilidade remota completa validada.
- Suporte Windows/macOS testado.

## O que está quebrado

Corrigido nesta revisão:

- `cargo fmt --all -- --check` falhava inicialmente por formatação.
- `cargo test --workspace --all-features` falhava em `signing::tests::which_on_path_finds_real_binary` por corrida de teste causada por alteração global de `PATH`.
- `tz maintenance` podia quebrar `tz restore` ao podar objetos referenciados por snapshots do oplog.
- Help/README prometiam `tz file restore`, `tz commit undo`, `commit --all`, sync com push e compatibilidade Git mais ampla do que o código entrega.

Riscos ainda abertos:

- `tz undo` pode sobrescrever conteúdo sujo rastreado; há teste que fixa esse comportamento.
- Escritas de `index`, refs, `oplog/state.json`, config e lockfiles ainda usam `fs::write` em vários pontos, sem padrão atômico consistente.
- `Index::load` não valida profundamente paths serializados antes de uso posterior em checkout/apply.

## Riscos técnicos

- **P0 - perda de dados:** undo/restore não preserva snapshots completos da working tree. Dirty tracked files podem ser sobrescritos.
- **P0/P1 - path traversal em metadados corrompidos:** paths vindos de `.tenzen/index`/snapshots deveriam ser validados antes de virar caminho no filesystem.
- **P1 - atomicidade:** refs/index/config/oplog state não têm escrita atômica uniforme; queda de energia pode corromper estado.
- **P1 - locks:** não há locking forte para operações concorrentes de CLI, refs, index e oplog.
- **P1 - compatibilidade Git:** README/spec prometem mais do que a arquitetura atual entrega.
- **P1 - maintenance:** corrigido para oplog, mas prune ainda precisa testes de corrupção/interrupção/concorrência.
- **P2 - performance:** status ainda caminha working tree e reabre/lê estruturas; bom para protótipo, não comprovado para monorepos reais.
- **P2 - UX:** algumas mensagens ainda carregam histórico de fase e há inconsistências de idioma/escopo.

## Matriz de conformidade

| requisito | status | evidência | teste existente | teste necessário | prioridade |
|---|---|---|---|---|---|
| Workspace Cargo com crates core/storage/oplog/diff/net/cli/tui | implementado | `Cargo.toml`, `crates/*/Cargo.toml` | build workspace | CI real | P1 |
| Core independente de CLI/TUI | implementado | `tenzen-core` não depende de `tenzen-cli`/`tenzen-tui` | clippy/test workspace | auditoria de API pública | P2 |
| Rust sem unsafe | implementado | `#![forbid(unsafe_code)]` nos crates | clippy | verificar dependências transitivas | P2 |
| SHA-256 padrão | implementado internamente | `ObjectId` 32 bytes, `sha2`, `.tenzen/objects` | hash/object tests | interop SHA-256 Git real | P1 |
| Compatibilidade SHA-1/Git | parcial | `tenzen-net::translate`, `.tenzen/git-map.json`, `GitRepoView` | phase5/phase10 local | repos Git reais variados, packfiles, tags | P1 |
| Ler/escrever `.git` reais | parcial/quebrado contra spec | leitura `.git` status; escrita vai para `.tenzen` ou push local traduzido | phase1 Git fallback, phase5/10 | alternância Git/Tenzen no mesmo repo | P1 |
| Packfiles/protocolo Git completo | parcial/ausente | usa `gix`; store interno loose sem packfiles | phase5 local | HTTP/SSH/GitHub/GitLab E2E | P1 |
| `tz init` | implementado | `commands/init.rs`, `Repository::init` | phase1 | permissões/umask/concorrência | P1 |
| `tz status` | implementado | `commands/status.rs`, `Repository::status` | phase1/2/9/14 | repos grandes, symlink/special files | P1 |
| `tz stage` | implementado | `commands/stage.rs`, streaming large | phase1/6/9 | path validation adversarial | P1 |
| `tz unstage` | implementado | `commands/unstage.rs` | phase1/6 | diretórios/pathspecs | P2 |
| `tz commit` | implementado | `Repository::commit`, signing opcional | phase1/4/7/9 | empty tree, hooks, signing verification | P1 |
| `tz commit undo` | ausente | handler retorna `not_implemented` | cli_smoke | implementar ou remover | P1 |
| `tz commit --all` | ausente | handler retorna `not_implemented` | cli_smoke | implementar ou remover | P2 |
| Branch list/create/switch/delete | implementado | `commands/branch.rs`, `refs.rs` | phase2/9 | validação nomes edge-case | P1 |
| `tz history` | implementado parcial | first-parent walker | phase2/9/13 | topo walk completo em merges | P2 |
| `tz history rewrite` | parcial | plan parser/replay | phase13 | conflitos/interrupção/atomicidade | P1 |
| `tz diff` | implementado parcial | `tenzen-diff`, `commands/diff.rs` | phase2/14 | binary/renames/pathspecs | P2 |
| `tz merge` | implementado parcial | `merge.rs`, 3-way merge | phase4/10 | criss-cross, rename, binary UX | P1 |
| Conflitos como objetos versionados | parcial | `ConflictEntry` no index, marker blob | phase4/TUI tests | compartilhar estado conflitado por clone/sync | P1 |
| `tz conflicts` | implementado | `commands/conflicts.rs` | phase4/manual | JSON schema mais rico | P2 |
| `tz resolve` | implementado parcial | editor/TUI paths | phase4/TUI | validação sem marcadores, binary | P1 |
| Oplog persistente | implementado parcial | `.tenzen/oplog/log.jsonl` + state | phase3/14 | corrupção/concorrência | P1 |
| Undo universal | parcial | snapshots refs/index/config; não WT completa | phase3 | dirty tree preservation | P0 |
| Redo | implementado parcial | `Oplog::redo` | phase3 | redo após manutenção/corrupção | P1 |
| Restore por op-id | implementado parcial | `Oplog::restore` | phase3 + novo phase6 | todos objetos antigos preservados | P1 |
| Large files nativo | parcial | `LargeFileStore`, pointer blobs | phase6/11 | remoto, partial download | P1 |
| `.tenzen/large.toml` versionado | parcial | config capturado por snapshots, não commitado automaticamente | phase6 | política versionada no histórico | P2 |
| Partial clone sob demanda | ausente | clone traduz todos objetos alcançáveis | nenhum | E2E com blobs faltantes/remoto | P1 |
| Monorepo automático | parcial | `sparse`, auto min-size threshold por objetos | phase11 | repo grande real, index incremental | P1 |
| Maintenance segura | parcial | `maintenance_prune`; corrigido para oplog | phase6 novo | locks/interruptions | P1 |
| Assinatura SSH | parcial | `ssh-key`, `SigningBackend::Ssh` | phase7/unit | verificação com ssh-keygen | P2 |
| Assinatura GPG | parcial | spawn `gpg` | unit/indireto | E2E com gpg real | P2 |
| Sigstore | parcial | detecta `gitsign`/`cosign`, spawn | unit sem ferramenta | E2E real | P2 |
| Dependências versionadas | parcial | manifest/lock/clone local | phase7 | update aplica working tree | P1 |
| TUI cinco telas | parcial/experimental | `tenzen-tui/src/screens/*` | TUI unit tests | smoke terminal real | P2 |
| JSON universal | parcial | global `--output json`, envelopes | phase9/manual | todos os comandos e schemas estáveis | P1 |
| Mensagens acionáveis | parcial | `miette`, sugestões branch/remote | phase9 | cobertura de todos erros | P2 |
| Ubuntu Linux foco | implementado/documentado | README ajustado | checks locais | CI Ubuntu | P1 |
| Windows/macOS | não suportado ainda | sem testes dedicados | nenhum | matriz futura | P3 |

## Comandos executados

| comando | resultado | resumo / correção |
|---|---|---|
| `cargo fmt --all -- --check` inicial | falhou | várias diferenças de formatação. Corrigido com `cargo fmt --all`. |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` inicial | passou | sem warnings antes das correções funcionais. |
| `cargo test --workspace --all-features` inicial | falhou | `signing::tests::which_on_path_finds_real_binary` falhou por corrida de `PATH`; corrigido. |
| `cargo check --workspace --all-features` inicial | passou | workspace compilava. |
| `cargo test -p tenzen-cli --test phase6 maintenance_preserves_objects_referenced_by_oplog_snapshots` | passou | teste novo para bug de maintenance/oplog. |
| `cargo fmt --all -- --check` final | passou | formatação limpa. |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` final | passou | sem warnings. |
| `cargo test --workspace --all-features` final | passou | 450 testes passaram. |
| `cargo check --workspace --all-features` final | passou | workspace compila. |
| `cargo bench -p tenzen-cli --bench vs_git` | passou | benchmarks executados; tempos abaixo. |
| `tz --help`, `tz branch --help`, `tz file restore --help`, `tz config --help` | passou | help corrigido para stubs/escopo real. |
| `tz init/status/stage/commit/branch/diff/merge/undo/redo/oplog/restore/large/dependency/ui --output json` em repos temporários | passou/esperado | `file restore` e `commit undo` retornam not implemented; `ui --output json` retorna erro estruturado. |
| `git init`, commit e `tz clone /tmp/source clone`, `tz sync --fetch-only` | passou | clone/sync local validados manualmente. |

Benchmarks observados:

- `init/tz`: 2.1767-2.5561 ms; `init/git`: 2.0810-2.6138 ms.
- `status_clean_50/tz`: 2.6668-3.0306 ms; `git`: 1.9356-2.5571 ms.
- `stage_one_file/tz`: 2.4784-2.7797 ms; `git`: 2.0201-2.4061 ms.
- `commit_one_file/tz`: 2.6435-3.1225 ms; `git`: 4.2140-5.2273 ms.

## Correções aplicadas

### Correções de build

- Formatação aplicada em arquivos Rust que falhavam no `cargo fmt --check`.
- `crates/tenzen-core/src/signing.rs`: wrapper `which_on_path` ficou `#[cfg(test)]` para evitar dead code.

### Correções de testes

- `crates/tenzen-core/src/signing.rs`: teste de Sigstore não altera mais `PATH` global; usa helper com PATH injetado.
- `crates/tenzen-cli/tests/phase6.rs`: adicionado teste que prova que maintenance preserva objetos referenciados por oplog; ajustado teste de prune para objeto manualmente órfão.

### Correções de bug

- `crates/tenzen-core/src/repo.rs`: `maintenance_prune` agora lê `.tenzen/oplog/log.jsonl`, desserializa snapshots `before`/`after` e marca objetos/large-objects alcançáveis antes de podar.

### Correções de documentação

- `README.md`: estado do projeto rebaixado para protótipo funcional; Ubuntu Linux como foco; compatibilidade Git e stubs documentados honestamente.
- `CHANGELOG.md`: adicionada seção de auditoria e removida afirmação de Fases 0-9 completas.
- `crates/tenzen-net/src/lib.rs`, `clone.rs`, `url.rs`: transportes não locais marcados como experimentais.

### Correções de CLI

- `tz --help`: `commit` e `sync` não prometem mais undo/push.
- `tz branch --help`: `switch` informa que atualiza tracked files.
- `tz file restore --help`: marcado como não implementado.
- Erro de identidade não sugere mais `tz config user.name`, que não existe.

## Próximas prioridades

### P0

- **Undo realmente seguro para working tree.** Motivo: hoje `apply_snapshot` pode sobrescrever dirty tracked files; isso viola a promessa forte de undo universal. Arquivos: `snapshot.rs`, `repo.rs`, `tenzen-oplog`. Abordagem: snapshot explícito de conteúdo de working tree afetado por operação, com store content-addressed e testes de dirty files.
- **Validação de paths carregados de metadados.** Motivo: `Index::load` e snapshots devem rejeitar `..`, absoluto, componente vazio e paths não UTF-8 antes de qualquer checkout/apply. Arquivos: `index.rs`, `snapshot.rs`, `repo.rs`. Abordagem: tipo validado para path serializado, migração de erro clara.

### P1

- **Escrita atômica e locking uniforme.** Motivo: refs/index/config/oplog state ainda podem corromper em queda/interrupção. Arquivos: `io_ctx.rs`, `refs.rs`, `index.rs`, `oplog/store.rs`, `config.rs`, `dependencies.rs`. Abordagem: helper `write_atomic_fsync`, lock de repo para mutações.
- **Implementar ou remover stubs da CLI.** Motivo: `tz file restore`, `tz commit undo`, `commit --all` ainda aparecem. Arquivos: `commands/file.rs`, `commands/commit.rs`, testes CLI. Abordagem: implementar com oplog ou mover para seção experimental.
- **Compatibilidade Git honesta.** Motivo: spec exige `.git` real; código usa `.tenzen`. Arquivos: `git_compat.rs`, `tenzen-net`, docs. Abordagem: definir contrato mínimo, testes com repos Git reais, limitar claims.
- **Conflitos compartilháveis.** Motivo: `ConflictEntry` no index não basta como objeto versionado completo. Arquivos: `index.rs`, `merge.rs`, object model. Abordagem: objeto de conflito persistente referenciado por commit.
- **Remote/large files.** Motivo: large store local não tem protocolo remoto nem download sob demanda. Arquivos: `large_store.rs`, `tenzen-net`. Abordagem: manifest de pointers, fetch sob demanda, testes com missing content.

### P2

- **Performance de monorepo.** Motivo: status/diff ainda são caminhadas simples. Arquivos: `repo.rs`, `index.rs`. Abordagem: cache incremental, benchmarks com árvores grandes.
- **TUI smoke real.** Motivo: há bons testes unitários, mas falta teste terminal/canvas/manual automatizado. Arquivos: `tenzen-tui`. Abordagem: harness de terminal headless.
- **Schemas JSON estáveis.** Motivo: cada comando define payload local; falta contrato versionado. Arquivos: `output.rs`, commands. Abordagem: tipos públicos compartilhados e snapshots por comando.

### P3

- **Planejamento macOS/Windows.** Motivo: fora do escopo atual. Arquivos: docs, path/permissões/symlink/locks. Abordagem: documentar diferenças e só implementar quando houver CI.
