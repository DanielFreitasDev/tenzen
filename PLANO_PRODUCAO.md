# Plano para Tenzen 100% pronto para produção

> Análise feita em 2026-05-22 sobre o branch `main` (commit `5c2103f`), com base em
> [`CODEX_REVIEW_TENZEN.md`](./CODEX_REVIEW_TENZEN.md) e [`CODEX_FIX_PLAN.md`](./CODEX_FIX_PLAN.md),
> validada por leitura do código atual.

## Estado atual (resumo honesto)

- **450 testes passam, build limpo no Ubuntu**, formatação e clippy ok no commit `5c2103f` (auditoria Codex já aplicada).
- **Nota Codex: 47/100** contra a spec original. O gap é real: spec promete `.git` drop-in, partial clone, conflito como objeto compartilhável, undo universal forte — código entrega tradução `.tenzen`, clone completo, `ConflictEntry` no index e undo que pode sobrescrever working tree suja.
- **Bugs P0 conhecidos ainda abertos**:
  1. `apply_snapshot` sobrescreve dirty tracked files (`crates/tenzen-core/src/snapshot.rs:485` documenta isso como trade-off aceito de Fase 3 — mas viola "undo universal seguro").
  2. `Index::load` confia em paths serializados; `RepoPath::from_str_unchecked` não valida `..`/absolutos/UTF-8 inválido.
  3. Escrita não-atômica em refs, config, oplog/state e index (`fs::write` direto em ~7 pontos do core, sem tmp+rename+fsync).
  4. Sem lock de repositório — duas instâncias de `tz` em paralelo podem corromper estado.
- **CLI ainda promete stubs**: `tz file restore`, `tz commit undo`, `tz commit --all` aparecem no help retornando `not_implemented`.

## O que "100% produção" significa aqui

Não é "fechar tudo da spec" (isso é v1.0+). É um produto que:

1. **Não perde dados.** Undo é reversível mesmo com working tree suja, escrita é atômica, paths são validados.
2. **Não mente.** CLI/help/README não prometem o que não entrega; stubs viram comandos reais ou somem.
3. **Aguenta uso concorrente.** Lock de repositório protege operações mutantes.
4. **Tem cobertura honesta dos fluxos críticos.** Testes de corrupção, interrupção e adversariais nos caminhos de dados.
5. **JSON schema é estável** para consumo por bots/CI.

Compatibilidade Git total, partial clone, protocolo remoto próprio, Sigstore E2E, Windows/macOS — fora do escopo de "produção 1.0". Documentar como experimental basta.

## Plano em três ondas

### Onda 1 — segurança de dados (P0, bloqueia produção)

| # | Tarefa | Arquivos | Critério de pronto |
|---|---|---|---|
| 1.1 | Snapshot de working tree afetada em cada operação destrutiva. Conteúdo content-addressed no object store; restauração não sobrescreve dirty sem registro. | `snapshot.rs`, `repo.rs`, `tenzen-oplog/src/op.rs` | Teste novo: editar arquivo tracked, rodar undo → conteúdo dirty preservado ou recuperável por `tz restore`. |
| 1.2 | Helper `write_atomic_fsync(path, bytes)` em `io_ctx.rs` (tempfile + rename + fsync da pasta pai). Aplicar em refs, index, config, oplog/state, large.toml, dependencies.toml, tenzen.lock. | `io_ctx.rs`, `refs.rs`, `index.rs`, `config.rs`, `tenzen-oplog/src/store.rs`, `dependencies.rs`, `large_policy.rs` | Teste de interrupção (matar processo entre write parcial e rename) deixa estado anterior intacto. |
| 1.3 | Tipo `SerializedPath` validado na desserialização do `index.json` e snapshots. Rejeitar `..`, absoluto, vazio, non-UTF-8. | `index.rs`, `snapshot.rs`, `repo.rs` (`RepoPath::from_str_unchecked`) | Testes adversariais: index com `../etc/passwd`, `/abs/path`, bytes inválidos → erro estruturado. |
| 1.4 | Lock de repositório (`.tenzen/lock`) com `flock`/`fcntl` em operações mutantes (`stage`, `commit`, `merge`, `undo`, `redo`, `restore`, `maintenance`). Timeout configurável + erro acionável. | novo `repo_lock.rs`, `repo.rs` | Teste concorrente: 2 `tz commit` simultâneos → 1 sucede, outro falha limpo. |

### Onda 2 — CLI honesta e schemas estáveis (P1)

| # | Tarefa | Arquivos |
|---|---|---|
| 2.1 | Implementar `tz commit undo` em cima do oplog (atalho seguro pra `tz undo` de último commit). | `commands/commit.rs` |
| 2.2 | Implementar `tz file restore <path>` (restaura arquivo desde HEAD ou OID específico, sem trocar branch). | `commands/file.rs`, `repo.rs` |
| 2.3 | Decidir: implementar `tz commit --all` (stage + commit) ou removê-lo do help. | `commands/commit.rs` |
| 2.4 | Tipos JSON públicos compartilhados em `tenzen-cli/src/output.rs` (envelope versionado `schema_version: 1`). Snapshots `insta` por comando. | `output.rs`, todos os `commands/*.rs` |
| 2.5 | Sugestões de erro auditadas — remover qualquer dica que aponte para subcomando inexistente (`tz config user.name`). | `error.rs`, `commands/*` |

### Onda 3 — robustez e testes adversariais (P1/P2)

| # | Tarefa | Arquivos |
|---|---|---|
| 3.1 | Testes de corrupção do oplog (`log.jsonl` truncado, `state.json` inválido) com mensagem clara em vez de panic. | `tenzen-oplog/src/store.rs`, `phase3.rs` |
| 3.2 | Smoke tests headless da TUI (abrir cada tela, verificar render não-vazio, navegação básica). | `tenzen-tui/tests/` (novo) |
| 3.3 | Testes de fixture com repos Git reais (tags, merges, executáveis, symlinks, binários). Confirmar/limitar claims de interop. | `phase5.rs`, `phase10_network.rs` |
| 3.4 | Política de retenção/compactação do oplog (limite por tamanho ou idade configurável). | `tenzen-oplog/src/store.rs`, `config.rs` |
| 3.5 | Bump para 0.2.0 + CHANGELOG marcando seguro contra perda de dados; remover do README qualquer reivindicação não comprovada. | `Cargo.toml`s, `CHANGELOG.md`, `README.md` |

## Fora do escopo de "produção 1.0"

Documento como experimental e mantenho stub honesto:

- Compatibilidade `.git` bidirecional / packfiles próprios
- Partial clone, sparse automático por tamanho
- Sigstore E2E real (mantém wrapper)
- Suporte Windows/macOS testado
- Protocolo de rede próprio para large files

## Sequenciamento recomendado

Onda 1 inteira antes de qualquer outra coisa — sem ela, "produção" é falso. Onda 2 pode ir em paralelo com 3.1/3.2 (não dependem). Estimativa grosseira: Onda 1 ~3-5 PRs, Onda 2 ~2-3 PRs, Onda 3 ~2-3 PRs.

## Critério de aceite final ("100% produção")

- [ ] Nenhum teste de perda de dados falha (dirty tree, interrupção, paths adversariais).
- [ ] Operações concorrentes não corrompem `.tenzen/`.
- [ ] `tz --help` não menciona comando que retorna `not_implemented`.
- [ ] Todo comando aceita `--output json` com envelope versionado e snapshot `insta` verde.
- [ ] README/CHANGELOG não fazem nenhuma reivindicação que não tenha teste correspondente.
- [ ] `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace --all-features` verdes no CI Ubuntu.
