# Prompt para Claude Code — Construindo o **Tenzen**

> Cole o conteúdo abaixo (da linha `---` em diante) diretamente no Claude Code, dentro de um diretório vazio. Ele foi escrito para ser executado em **fases**: não tente construir tudo de uma vez. Trabalhe fase por fase, validando com testes antes de avançar.

---

# PROJETO: Tenzen — O sistema de controle de versão que o Git deveria ser

Você é um engenheiro de sistemas sênior especialista em Rust, controle de versão distribuído e design de ferramentas de linha de comando. Vamos construir do zero um VCS chamado **Tenzen** (binário: `tz`), escrito inteiramente em Rust.

O Tenzen NÃO é um clone do Git. É uma reinterpretação moderna que mantém o modelo distribuído genial do Git, é **compatível com repositórios Git existentes**, mas conserta as dores históricas: CLI confusa, ausência de undo universal, conflitos tratados como "estado quebrado", arquivos grandes via gambiarra, monorepos lentos, SHA-1 legado e submódulos odiados.

## Princípios de design inegociáveis

1. **Memory-safe e rápido**: Rust idiomático, sem `unsafe` exceto onde estritamente justificado e documentado. Performance comparável ao Git em C.
2. **Compatibilidade Git**: Tenzen deve ler e escrever repositórios `.git` reais (objetos, refs, packfiles, protocolo de rede). Um dev deve poder usar `tz` num repo clonado com `git` e vice-versa. Use a crate `gix` (gitoxide) como base de interoperabilidade sempre que possível, mas construa as abstrações próprias do Tenzen por cima.
3. **CLI legível e previsível**: verbos coerentes, zero ambiguidade. Nada de um comando fazer cinco coisas diferentes. Mensagens de erro que dizem exatamente o que fazer a seguir.
4. **Undo universal e seguro**: toda operação destrutiva é reversível por design, não por acidente (como o `reflog`).
5. **Conflitos são cidadãos de primeira classe**: nunca colocam o repo em "modo emergência".
6. **Tudo nativo**: arquivos grandes, monorepos e SHA-256 fazem parte do núcleo, não de plugins.
7. **Visual quando ajuda**: além da CLI, uma TUI rica para diff, histórico e resolução de conflitos.

## Stack técnica recomendada

- **Linguagem**: Rust (edição 2021+), workspace Cargo com múltiplos crates.
- **CLI**: `clap` v4 (derive API) com subcomandos hierárquicos.
- **Interop Git**: `gix` (gitoxide) para objetos, refs e packfiles; `gix-transport` para protocolo de rede.
- **TUI**: `ratatui` + `crossterm` para a interface visual de terminal.
- **Hashing**: `sha2` (SHA-256 padrão) com camada de compatibilidade SHA-1.
- **Diff**: `similar` ou `imara-diff` para diffs de texto de alta qualidade (algoritmo Myers/Histogram).
- **Serialização de metadados internos**: `serde` + formato binário compacto (`bincode` ou `postcard`) para o log de operações.
- **Concorrência**: `rayon` para operações paralelizáveis (status, checagem de blobs).
- **Erros**: `thiserror` para erros de biblioteca, `miette` para erros de CLI ricos e contextualizados (com sugestões e dicas).
- **Testes**: `cargo test` + `insta` (snapshot testing) + `assert_cmd` (testes de CLI end-to-end).

## Arquitetura — workspace de crates

```
tenzen/
├── Cargo.toml                 # workspace
├── crates/
│   ├── tenzen-core/           # modelo de objetos, refs, índice, repositório
│   ├── tenzen-storage/        # backend de armazenamento, packfiles, large-file store
│   ├── tenzen-oplog/          # log de operações + undo universal
│   ├── tenzen-diff/           # engine de diff/merge, conflitos como objetos
│   ├── tenzen-net/            # protocolo de sync (compatível Git) + transporte
│   ├── tenzen-cli/            # binário `tz`, parsing de comandos, saída
│   └── tenzen-tui/            # interface visual (ratatui)
└── tests/                     # testes de integração end-to-end
```

A `tenzen-core` é o coração: NÃO deve depender de CLI nem de TUI. Tudo que a CLI e a TUI fazem deve ser possível via uma **API Rust pública e estável** (`repo.status()`, `repo.commit()`, `repo.diff()`, `repo.merge()`, `repo.sync()`, `repo.undo()`). Isso permite que editores e ferramentas externas integrem sem parsear texto da CLI.

---

# OS 8 PROBLEMAS A RESOLVER (especificação detalhada)

## 1. Undo universal nativo (`tenzen-oplog`)

Toda operação que altera o repositório (`commit`, `reset`, `rebase`, `pull`, `merge`, `checkout`) registra uma entrada imutável no **log de operações**, gravado dentro do próprio repositório. Inspire-se no operation log do Jujutsu.

Comandos:
```
tz undo                      # desfaz a última operação
tz redo                      # refaz
tz oplog                     # lista o histórico de operações com IDs legíveis
tz restore <op-id>           # restaura o estado completo do repo para aquele ponto
```

Requisito: NENHUMA operação deve ser irreversível por padrão. Cada entrada do oplog guarda os refs e o estado da working tree antes/depois. `tz undo` deve sempre funcionar, inclusive após um "reset --hard" equivalente.

## 2. CLI sem ambiguidade (`tenzen-cli`)

Substitua a sopa de letrinhas do Git (`checkout`/`reset`/`restore`/`switch`) por verbos hierárquicos e coerentes:

```
tz init / tz clone <url>
tz status
tz stage <path> / tz unstage <path>
tz commit -m "msg"
tz commit undo                 # equivalente seguro a reset do último commit
tz branch list / create / switch / delete
tz file restore <path>         # restaura arquivo (nunca troca branch)
tz history                     # log visual
tz history rewrite             # rebase interativo, com nome honesto
tz sync                        # pull + push inteligente (fetch, rebase/merge configurável, push)
tz diff [--staged]
tz merge <branch>
tz undo / tz redo
```

Regra: **um verbo = uma intenção**. Nada de flags que mudam radicalmente o comportamento de um comando. Quando o usuário errar, sugira o comando certo ("você quis dizer `tz branch switch main`?").

## 3. Conflitos como objetos de primeira classe (`tenzen-diff`)

Quando ocorre um conflito, o repositório NÃO entra em estado travado. O conflito vira um objeto versionado:

- É possível **commitar com conflitos pendentes** (o commit guarda os conflitos marcados).
- É possível continuar trabalhando, trocar de branch e voltar.
- É possível **compartilhar** um estado conflitado com outra pessoa.
- Descendentes de um commit reescrito são **rebaseados automaticamente** (estilo Jujutsu).

Comandos:
```
tz conflicts                   # lista conflitos pendentes
tz resolve <path>              # abre o resolvedor (TUI) para um arquivo
tz resolve --tool tui          # resolvedor visual de três vias
```

## 4. Arquivos grandes nativos (`tenzen-storage`)

Sem plugin separado tipo Git LFS. O suporte é interno:

```
tz large track "assets/*.psd" "videos/*.mp4" "datasets/*.zip"
tz large status
```

- Arquivos rastreados como grandes são guardados por conteúdo (content-addressed) num store local/remoto.
- `tz clone` faz **download parcial e sob demanda**: baixa só os blobs que o checkout atual precisa.
- Configuração de regras vive versionada num arquivo `.tenzen/large.toml`.

## 5. Monorepos e projetos gigantes como padrão (`tenzen-core` + `tenzen-storage`)

O que no Git exige `--filter=blob:none`, sparse-checkout manual e Scalar deve ser **automático** no Tenzen:

```
tz clone empresa/projeto-gigante
```

Detecta tamanho do repo e ativa sozinho: partial clone (blobs sob demanda), sparse checkout inteligente (baixa só o que está na working tree), manutenção em segundo plano (compactação de packfiles, prune), e indexação incremental para `status` rápido. O usuário comum nunca precisa entender esses detalhes.

## 6. SHA-256 por padrão (`tenzen-core`)

Repositórios novos nascem em SHA-256. Compatibilidade total com SHA-1 para repos antigos (detecção automática, tradução de hashes na fronteira de interop). Assinatura de commits é simples e idiomática:

```
tz config signing on          # liga assinatura por padrão
tz commit -m "msg"            # já assinado, sem ritual de GPG manual
```

Suporte a assinatura via SSH keys e Sigstore além de GPG.

## 7. Dependências versionadas em vez de submódulos (`tenzen-core`)

Substitua os odiados submodules por um modelo claro de "workspaces/dependências versionadas":

```
tz dependency add libs/parser <url> --ref v2.1.0
tz dependency update
tz dependency lock              # gera tenzen.lock determinístico
```

Deve ser tão fluido quanto um gerenciador de pacotes moderno (pense em Cargo/npm), não uma gambiarra histórica.

## 8. API interna estável + integrações (`tenzen-core`)

Exponha uma API Rust pública, versionada e documentada (`repo.status()`, `repo.commit()`, etc.) para que IDEs, plataformas e CI integrem sem parsear texto. Adicione também:

```
tz --output json <qualquer-comando>   # saída estruturada machine-readable
```

para que ferramentas externas consumam resultados sem regex.

---

# A INTERFACE VISUAL (`tenzen-tui`)

Além da CLI, construa uma TUI rica com `ratatui` + `crossterm`, acessível por `tz ui` (ou subcomandos específicos abrindo a tela relevante). Telas obrigatórias:

1. **Diff viewer** (`tz diff --ui`): diff lado a lado (split) e unificado, com syntax highlighting, navegação por hunk, e diff por palavra (word-level), não só por linha. Suporte a temas claro/escuro.
2. **Histórico/grafo** (`tz history --ui`): grafo de commits em ASCII/Unicode com branches coloridas, navegação por teclado, busca, e painel de detalhes do commit selecionado (diff + metadados).
3. **Resolvedor de conflitos** (`tz resolve --ui`): visão de três vias (base / nosso / deles) com ações de teclado para escolher hunks, edição inline e preview do resultado.
4. **Status interativo** (`tz status --ui`): stage/unstage de arquivos e hunks individuais por teclado (estilo `git add -p`, porém visual e agradável).
5. **Operation log visual** (`tz oplog --ui`): linha do tempo das operações com preview do que cada `undo`/`restore` faria antes de confirmar.

A TUI deve ser fluida, com atalhos consistentes (estilo vim opcional), rodapé com ajuda contextual e zero travamento em repos grandes (renderização incremental).

---

# PLANO DE EXECUÇÃO EM FASES

Construa **uma fase por vez**. Ao final de cada fase: compile sem warnings (`cargo clippy` limpo), escreva testes, e me mostre um resumo do que foi feito antes de seguir.

- **Fase 0 — Fundação**: workspace Cargo, estrutura de crates, CI básico, `tz --version`/`tz --help`, esqueleto de erros com `miette`.
- **Fase 1 — Core mínimo**: `init`, modelo de objetos (blob/tree/commit) em SHA-256, índice/staging, `stage`/`status`/`commit`. Interop de leitura de repos Git via `gix`.
- **Fase 2 — Branches e histórico**: refs, `branch` (list/create/switch/delete), `history`, `diff` (texto, via `imara-diff`).
- **Fase 3 — Undo universal**: `tenzen-oplog`, `undo`/`redo`/`oplog`/`restore`. Todas as operações anteriores passam a registrar no oplog.
- **Fase 4 — Merge e conflitos de primeira classe**: `merge`, conflitos como objetos versionados, `conflicts`/`resolve`.
- **Fase 5 — Sync/rede**: `clone`/`sync` compatíveis com protocolo Git via `gix-transport`.
- **Fase 6 — Arquivos grandes + monorepo**: store de large files, partial/sparse automático, manutenção em background.
- **Fase 7 — SHA-256, assinaturas, dependências**: assinatura simples, `dependency` (workspaces versionados), `tenzen.lock`.
- **Fase 8 — TUI completa**: as cinco telas visuais com `ratatui`.
- **Fase 9 — Polimento**: saída `--json`, mensagens de erro com sugestões, documentação da API pública, benchmarks vs Git.

---

# PADRÕES DE QUALIDADE

- Rust idiomático, `cargo fmt` + `cargo clippy -- -D warnings` sempre limpos.
- Cada crate com testes unitários; testes de integração end-to-end da CLI com `assert_cmd` e snapshots com `insta`.
- Documentação (`///`) em toda a API pública de `tenzen-core`.
- Commits atômicos e descritivos (você mesmo deve usar boas mensagens).
- Nada de `unsafe` sem justificativa documentada.
- Mensagens de erro SEMPRE acionáveis: o que aconteceu, por quê, e o próximo passo.

# COMECE AGORA

Comece pela **Fase 0**: monte o workspace Cargo com os crates listados, configure `clippy`/`fmt`, e entregue um `tz --help` que já liste a árvore de comandos planejada (mesmo que os comandos ainda não estejam implementados, com mensagens "not yet implemented" claras). Depois me mostre a estrutura criada e aguarde meu OK para a Fase 1.
