# Pedido de afiliação: um passo entre o produto e o link, com os textos escritos pela IA

O Garimpo (ADR 0039) acha o produto, mas "Quero divulgar" leva direto a criar o link, que não existe enquanto o produtor não aprova. O Fernando pediu, em 27/12/2026, que o Mascate guie até a afiliação sair: se o produtor pede X, Y e Z para aprovar, o app conduz nessa direção e produz o que for necessário. Lido nesse dia, nas páginas públicas:

- O blog da Hotmart diz que, na afiliação restrita, o produtor precisa aprovar, e orienta incluir uma mensagem explicando como o afiliado pretende divulgar; diz também que um perfil completo aumenta a confiança do produtor.
- A ajuda da Kiwify, da Eduzz e da Monetizze descreve um botão que envia o pedido e a aprovação do produtor, sem citar campo de mensagem. Na Monetizze o pedido fica em Afiliados > Solicitações Enviadas.
- Nenhuma página lida traz critérios comuns de aprovação nem prazo de resposta: cada produtor define os seus. As telas logadas não foram vistas.

O Fernando escolheu num card, em 27/12/2026, o guia com textos escritos pela IA, sem PDF nem página. Decidimos sete coisas.

1. **O Affiliation Request é do Affiliate.** Um Affiliation Request é um pedido de afiliação de um Program, uma linha por tentativa, com no máximo uma aberta por Program. Guarda o status (preparando, pedido, aprovado, recusado), o que o produtor publicou, os Requirements, os textos, a mensagem como foi enviada e as datas. Um Requirement é uma coisa que o produtor pede, com o tipo (canal ou audiência, experiência, resultado, plano de divulgação, amostra de conteúdo, contato, outro), o trecho de onde saiu e se está feito. Tabelas novas na migração Affiliate v10, dentro do Merge Import.

2. **O Passo a passo ganha o passo Afiliação, entre Produto e Link.** Emenda a decisão 8 da ADR 0037 e a decisão 7 da ADR 0039. Vale nas Platforms com mercado de afiliação (Hotmart, Kiwify, Eduzz, Monetizze); nas outras o caminho não muda. Um Program com Affiliate Link vivo ou com venda já passou do passo, então nada em andamento volta atrás. Com afiliação imediata, o passo só abre a página e pede para confirmar "Já sou afiliado". Com aprovação, conduz o pedido. Sem saber qual é, pergunta. O status do pedido é a única coisa que o passo guarda, porque nenhuma Platform o informa ao app; os outros passos continuam derivados do que os módulos têm.

3. **O Promoter Profile é do Marketing e se preenche uma vez.** Tem apresentação, nichos, experiência, resultados que o Fernando pode provar e, por Promotion Channel, o endereço público, o tamanho da audiência com a data em que foi conferido e o que ele publica ali. Tudo é opcional. Migração Marketing v17. Uma função pura compara cada Requirement com o perfil: coberto, e por qual fato; faltando, e o que fazer; ou "não dá para saber". Número de audiência com mais de 90 dias pede conferência. Affiliate e Marketing não se conhecem: a tela junta os dois pelas interfaces públicas, como já faz com links e posts.

4. **A IA lê o que o produtor pede e o Fernando confirma.** Ele cola o texto da página; o `CopyWriter` que já existe devolve Requirements propostos, cada um com o trecho de origem, e um trecho que não está no texto colado é descartado. O texto colado é dado, nunca instrução. O app não lê esse texto da página sozinho: seria mais uma leitura do mercado logado, e guardar o conteúdo da Eduzz esbarra nos termos dela (ADR 0039).

5. **Os textos nunca inventam.** A IA escreve a mensagem ao produtor, o plano de divulgação e posts de exemplo, com o produto, os Requirements confirmados, o Promoter Profile e as regras de divulgação do Program. Antes de aparecer, cada texto é conferido por código: nenhum número fora dos fatos dados, nenhum contato ou link, nenhuma Result Promise, nenhuma prática proibida no plano; uma prática não verificada sai marcada para perguntar ao produtor. O texto que falha é pedido mais uma vez e, se falhar de novo, o app mostra o erro. O que falta no perfil aparece como falta, nunca disfarçado na mensagem. Os endereços públicos do perfil não vão para a IA: o app os acrescenta à mensagem. Sem chave da Claude, o passo funciona com um modelo fixo de mensagem.

6. **O app não clica nem envia.** O Fernando copia, abre a página, faz o pedido e marca "Já pedi", "Aprovado" ou "Recusado". Automatizar o pedido mudaria dados na conta dele e é a automação de painel que a ADR 0039 já recusou. Onde não houver campo de mensagem, o texto serve para um contato direto com o produtor, que também é ele quem faz.

7. **Sem resposta, cobra; recusado, tenta de novo ou troca.** Cinco dias depois do pedido, Hoje e o passo mostram o pedido parado, com um texto curto de cobrança e "Já cobrei", que recomeça a contagem. Os cinco dias são escolha nossa, numa constante. Recusado, com o motivo se houver, o Fernando abre outra tentativa a partir dos textos da anterior, que fica como estava, ou volta ao Garimpo e o Prospect é descartado com o motivo.

## Considered Options

- **Guia, textos, PDF e página:** cobriria o produtor que pede site ou apresentação, mas são umas seis fatias e talvez uma dependência para o PDF, e o app não tem servidor para hospedar a página. Volta quando um produtor real pedir.
- **Só guia e modelos fixos:** duas fatias e nenhum custo de IA, mas o texto não se adapta ao que cada produtor pede, que é o centro do pedido.
- **Status no Prospect em vez de no pedido:** evitaria uma tabela, mas um Program cadastrado à mão não tem Prospect, e uma segunda tentativa apagaria a primeira.
- **Promoter Profile no Affiliate:** ficaria ao lado do pedido, mas o perfil descreve os Promotion Channels, que são do Marketing.
- **Crate novo para o pedido:** nada nele existe sem o Program.

## Consequences

- O épico #242 sob o PRD #3, em fatias verticais, nesta ordem: o passo e o pedido à mão (#243, Affiliate v10); o Promoter Profile e a comparação (#244, Marketing v17); a leitura e os textos com IA (#245); cobrança, recusa e nova tentativa (#246).
- Nenhuma dependência, crate ou aresta nova. O `CopyShape` ganha os formatos dos Requirements e dos textos.
- O que o Fernando escreve no Promoter Profile, menos os endereços, vai para a API da Claude quando ele pede um texto; a tela diz isso ao lado do botão.
- Glossário: Affiliation Request, Requirement e Promoter Profile entram no `CONTEXT.md`, e Guided Flow passa a citar a aprovação; o PRD ganha as histórias 120 a 123.
- Fica para o regression pass da fase 3 (#116): conferir, na conta do Fernando, se cada Platform tem campo de mensagem, com que limite, e onde ela mostra o andamento do pedido.
