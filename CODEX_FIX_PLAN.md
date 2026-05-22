# Plano de Correção do Tenzen

## Fase 0 — Build limpo no Ubuntu Linux

Objetivo:

* compilar sem warnings
* testes básicos passando
* clippy limpo
* fmt limpo

Tarefas:

* Manter CI Ubuntu com `cargo fmt --all -- --check`.
* Manter CI Ubuntu com `cargo clippy --workspace --all-targets --all-features -- -D warnings`.
* Manter CI Ubuntu com `cargo test --workspace --all-features`.
* Rodar `cargo check --workspace --all-features`.
* Bloquear regressões de testes que alteram env global sem isolamento.
* Remover claims de docs que dependam de testes não existentes.

## Fase 1 — CLI honesta e comandos básicos

Objetivo:

* comandos principais funcionais
* help correto
* remover promessas falsas
* marcar recursos experimentais

Tarefas:

* Implementar ou remover do help: `tz file restore`, `tz commit undo`, `tz commit --all`.
* Padronizar payload JSON por comando e documentar schemas.
* Garantir erro claro fora de repo Tenzen e em repo `.git` read-only.
* Revisar todos os `about`/doc comments usados por clap.
* Separar comandos estáveis de experimentais no README.

## Fase 2 — Core VCS sólido

Objetivo:

* init/status/stage/commit/diff/history/branch confiáveis
* armazenamento consistente
* sem perda de dados

Tarefas:

* Validar paths carregados de `.tenzen/index`, snapshots, refs e manifests.
* Criar helper de escrita atômica com tempfile, rename e fsync.
* Aplicar escrita atômica a index, refs, config, lockfiles e oplog state.
* Criar lock de repositório para operações mutantes.
* Expandir testes Linux para symlinks, permissões, arquivos especiais e corrupção.
* Trocar mensagens de erro internas por diagnósticos acionáveis onde faltam.

## Fase 3 — Oplog, undo e redo

Objetivo:

* undo universal real
* redo real
* logs persistentes
* testes de recuperação

Tarefas:

* Capturar conteúdo da working tree afetado por cada operação, não só refs/index.
* Garantir que dirty tracked files possam ser recuperados após undo/restore.
* Adicionar reachability do oplog a todo pruning, incluindo large objects.
* Testar interrupção entre append de log e atualização de state.
* Testar redo após maintenance, restore e nova operação.
* Definir política de retenção/compactação segura do oplog.

## Fase 4 — Merge e conflitos

Objetivo:

* merge seguro
* conflitos representados corretamente
* resolve confiável
* testes end-to-end

Tarefas:

* Promover `ConflictEntry` para objeto persistente/versionado no object store.
* Permitir compartilhar estado conflitado via commit/clone/sync com testes reais.
* Melhorar merge-base para múltiplas bases/criss-cross.
* Cobrir binary conflicts, add/delete, mode changes e renames.
* Fazer `resolve` validar estado final ou oferecer modo explícito para aceitar marcadores.
* Garantir que merge não sobrescreve dados sem snapshot recuperável.

## Fase 5 — Large files e manutenção

Objetivo:

* large files nativo
* manutenção automática estilo `git gc --auto`
* prune seguro
* testes com arquivos grandes

Tarefas:

* Definir protocolo/remoto para large objects.
* Implementar fetch sob demanda de pointer blobs faltantes.
* Testar arquivos grandes reais por streaming sem carregar tudo em memória.
* Transformar `large.toml` em configuração versionada de projeto quando apropriado.
* Fortalecer auto-maintenance com locks e falha segura.
* Adicionar testes de pruning com oplog, branches remotos, conflitos e dependências.

## Fase 6 — Compatibilidade Git

Objetivo:

* interoperabilidade real onde prometida
* limites documentados
* testes com repositórios Git reais

Tarefas:

* Definir contrato: read-only `.git`, import/export, push, ou operação direta.
* Criar fixtures de repos Git reais com tags, merges, executáveis, symlinks, binários e packfiles.
* Validar HTTP/HTTPS/SSH contra remotos controlados em CI.
* Testar push com Git lendo o resultado depois.
* Documentar claramente o que não é compatível.
* Evitar claims de "drop-in replacement" até haver provas.

## Fase 7 — Segurança e assinaturas

Objetivo:

* GPG
* SSH signing
* Sigstore via wrapper `cosign`/`gitsign`
* erros claros quando ferramentas externas não existem

Tarefas:

* Adicionar `tz verify` ou verificação interna de commits assinados.
* Testar SSH signing com `ssh-keygen -Y verify`.
* Testar GPG com keyring temporário no CI.
* Testar Sigstore em modo controlado ou mockado sem depender de OIDC real.
* Validar permissões de chave no Linux e mensagens para chaves criptografadas.
* Não esconder falhas de spawn/stdin/stderr de ferramentas externas.

## Fase 8 — TUI e UX avançada

Objetivo:

* TUI funcional
* mensagens melhores
* saída JSON consistente

Tarefas:

* Criar smoke tests headless para abrir cada tela e verificar render não vazio.
* Testar navegação básica em terminal real ou pseudo-terminal.
* Garantir que ações destrutivas na TUI tenham confirmação e oplog.
* Documentar atalhos somente onde implementados.
* Estabilizar schemas JSON para automação.
* Revisar idioma/terminologia das mensagens CLI.

## Fase 9 — Preparação futura para macOS/Windows

Objetivo:

* documentar diferenças
* isolar pontos dependentes de Linux
* planejar suporte futuro sem complicar o código agora

Tarefas:

* Manter README dizendo que Ubuntu Linux é o alvo principal atual.
* Mapear dependências de Unix: permissões executáveis, symlinks, locks, rename atomic, paths.
* Adicionar testes Linux que fixem o comportamento esperado antes de portar.
* Só ativar CI macOS/Windows quando houver decisão de escopo.
* Evitar camadas cross-platform grandes até os invariantes Linux estarem sólidos.
