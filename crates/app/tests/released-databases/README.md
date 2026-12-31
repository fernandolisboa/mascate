# Bancos de exemplo por versão

Um banco por versão publicada, escrito pela própria versão com
`cargo test -p mascate -- --ignored write_this_versions_sample_database` no PR de release.
O teste `every_released_database_migrates_to_this_version` migra cada um até a versão
atual, com Backup antes, e confere que o que o dono salvou continua lá.

- `0.1.0.db`: a `main` antes das atualizações (#8), que nunca virou release. É o banco que
  quem rodou o app em desenvolvimento tem hoje.
- `0.2.0.db`: a primeira release, com a fase 1 inteira.
- `0.3.0.db`: a fase 2, com comissões, Payouts, regras de divulgação, Affiliate Links,
  Offer Posts na fila do Telegram (pausada) e o calendário de Sales Events.
- `0.4.0.db`: o Merge Import, com uma mesclagem já vista de uma cópia do outro computador
  que trouxe um Fornecedor e perdeu o conflito da alíquota de imposto.
- `0.5.0.db`: os canais de venda novos e a fase 3, com o Produto anunciado também na Shopee
  com o preço baixado pelo dono, um canal do Pinterest com a pasta escolhida e o link curto
  do Affiliate Link com os seus cliques.
- `0.6.0.db`: o Work Context e o lucro por canal, com a Shopee escolhida na barra de título,
  um Program da Kiwify adicionado antes da primeira venda, uma Promotion Spend digitada e um dia
  do relatório do Google Ads no canal do Telegram, o Maximum Daily Budget baixado e o Ad Group
  da campanha.
- `0.7.0.db`: os anúncios sob encomenda, com o anúncio do Mercado Livre marcado sob encomenda
  (15 dias, 2 pedidos de cada vez), uma venda nele com mais unidades do que há no estoque e a
  compra feita para essa venda.
- `0.8.0.db`: o Garimpo, com um produto da Hotmart lido na vitrine e no mercado de afiliação e
  com o suporte do produtor digitado à mão, um produto da Monetizze escolhido em "Quero divulgar"
  (com o seu Program adicionado antes da primeira venda) e um da Kiwify colado e descartado.
- `0.9.0.db`: as categorias do dono, com uma que junta duas categorias do Mercado Livre e filtra
  por palavras-chave, e uma oferta guardada pela busca do próprio Mercado Livre.
- `0.10.0.db`: o pedido de afiliação guiado, com o pedido já enviado e cobrado ao produtor do
  produto da Monetizze escolhido no Garimpo (mensagem, plano e um requisito) e o perfil de
  divulgador preenchido, mais o texto grande e a janela maximizada.
