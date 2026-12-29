# Falhas em segundo plano em Hoje, e cada canal sincronizado por si

A revisão do app de 29/12/2026 achou duas coisas ligadas. Quase tudo o que o Mascate faz sozinho (perguntas, Reputation, Promotions, Fees, Money Releases, envio de estoque, fila de posts) falhava em silêncio: o motivo ia para o registro de erros, que ninguém abre, e a tela só ficava velha. E o Sync andava em fila: os canais um depois do outro, e as perguntas só depois dos pedidos de todos, então uma Platform lenta atrasava as outras e uma que falhava podia esconder o que as outras trouxeram. Decidimos cinco coisas.

1. **Cada trabalho em segundo plano diz como terminou, num registro só.** O app guarda em memória, por trabalho e por Connection (ou painel, ou o próprio app), por que a última rodada falhou e desde quando. Uma rodada substitui inteiro o que o mesmo trabalho tinha deixado: quem não aparece nela deu certo ou deixou de ser consultado. Vale para a rodada automática e para a do botão. Não vai para o banco: ao abrir, todo trabalho roda de novo e diz como está.

2. **Hoje abre com o que não funcionou.** Uma área nova, no topo, mostra cada motivo uma vez, com tudo o que ele parou, desde quando e um botão para onde se resolve. Logins recusados vêm primeiro e levam a Conexões. Junta o registro com o estado das Connections (expirada, cofre do sistema ilegível) e segue o Work Context (ADR 0037), com o que é do app sempre visível.

3. **Um login recusado num Sync aparece, mas não desliga o canal.** Conexões mostra "Expirada" e Hoje pede para reconectar, e o Sync seguinte tenta de novo. Marcar a Connection como expirada pararia tudo daquele canal até o Fernando agir, e a Amazon responde do mesmo jeito quando falta só um papel (as Fees, por exemplo) e o resto funciona. Telegram, Pinterest, Instagram e Short.io continuam parando na recusa, como já era.

4. **Os canais sincronizam lado a lado.** Os adapters bloqueiam enquanto esperam a rede, então cada canal ganha uma thread durante a rodada (`std::thread::scope`, sem dependência nova). Os Orders de um canal, ou a falha dele, chegam à tela e às notificações quando ele responde. O estoque continua saindo só depois que todos os canais responderam sobre os Orders, com sucesso ou não (ADR 0017 e 0033), mas não espera Fees nem Money Releases. O mesmo vale para anúncios, qualidade, Promotions, Product Ads, reprecificação e Commissions; os painéis de afiliado seguem um por vez, porque dividem o navegador. Pedidos, perguntas, Reputation, Promotions e Product Ads têm cada um o seu ciclo, com o mesmo intervalo.

5. **O botão Sincronizar conta o resultado inteiro, uma linha por canal.** O que deu certo e o que falhou aparecem juntos, em vermelho se algo falhou.

Emenda a decisão 2 da ADR 0033: os Orders deixam de ser lidos na ordem dos canais. Se dois canais venderam a última unidade entre dois Syncs, ela fica com o Order lido primeiro, e não com o do canal mais alto na ordem; o outro vira "Vendido sem estoque", como antes. A ordem dos canais continua decidindo a divisão do estoque.

## Considered Options

- **Só notificação do sistema:** aparece uma vez e some, e uma Platform fora do ar por uma hora viraria uma dúzia delas. Hoje mostra o que ainda está errado agora.
- **Guardar as falhas no banco:** daria histórico, mas o registro de erros já é o histórico, e uma falha velha lida na abertura estaria errada até o primeiro Sync.
- **Continuar em fila, com um prazo por canal:** simples, mas o prazo certo não existe: o primeiro Sync de um canal pode demorar minutos com razão.
- **Mandar o estoque de cada canal assim que ele responde:** mais rápido, mas devolveria à venda uma unidade que outro canal acabou de vender (ADR 0033).
- **Tornar as portas assíncronas:** o caminho mais comum em Rust, mas mudaria todos os adapters e os testes deles para resolver a espera de meia dúzia de threads.

## Consequences

- As escritas no banco continuam uma por vez: cada Sync lê a rede antes de abrir a transação, e a espera do SQLite (5 s) cobre a fila curta entre canais.
- Um trabalho novo em segundo plano entra no `Job` do app e chama `background::ran` ao terminar; sem isso, a falha dele volta a ser silenciosa.
- `MirroredStock` passa a dizer o canal do Listing, para a falha de envio dizer onde o estoque ficou velho.
- Um canal que não responde segura o envio de estoque de todos até a tentativa dele acabar.
- Sem migração, sem dependência e sem aresta nova no teste de arquitetura.
