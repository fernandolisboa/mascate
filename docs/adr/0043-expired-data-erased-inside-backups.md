# Dados vencidos apagados dentro dos Backups

O ADR 0018 dá prazo aos dados do comprador, e o app já os apaga do banco e das etiquetas em PDF. Eles continuavam em dois lugares: nos Backups, até cada um sair do rodízio (com 365 Backups, até um ano depois do prazo), e em `<banco>.replaced`, o banco que um Restore substituiu, que só o Restore seguinte apaga. O Fernando escolheu, em 31/12/2026, apagá-los também ali. Decidimos seis coisas.

1. **O módulo dono do dado declara o que vence; a Platform mexe nos arquivos.** O Commerce declara uma `Erasure` (tabela, quais linhas venceram e o que gravar nelas) e a usa também no banco vivo, então a regra existe uma vez só. `Backups::erase_expired` a aplica a cada cópia. A Platform não conhece Orders e o Commerce não conhece arquivos.
2. **A cópia nunca é editada no lugar.** O app confere a integridade do Backup, escreve uma cópia ao lado, apaga nela os dados, refaz o arquivo com `VACUUM`, para que nada sobre no espaço livre, confere de novo e só então troca um pelo outro. Uma falha ou queda de energia no meio deixa o Backup como estava. O que sobrar de uma cópia interrompida sai depois de um dia. Uma cópia com journal ao lado, como o `.replaced`, antes recebe o que ele guarda, e o journal é removido.
3. **O Backup continua na versão que o gravou.** Nada é migrado: a `Erasure` só usa colunas que existem desde a criação da tabela, e um Backup de antes da tabela não muda. Um teste passa pelo banco de exemplo de cada versão publicada. Quem renomear uma dessas colunas precisa tratar os Backups antigos.
4. **`updated_at` não muda dentro da cópia.** No Merge Import vence a alteração mais recente (ADR 0032): com a data da limpeza, um Order velho de um Backup venceria o do banco.
5. **Uma reescrita por dia, no máximo.** A limpeza roda nas mesmas horas que a do banco (abertura, cada Sync, prazo encurtado). Dentro dos Backups, o que vence até o fim do dia (UTC) sai na primeira rodada dele, e a cópia já limpa não é aberta de novo no mesmo dia. Sem isso, cada Sync reescreveria todos os Backups, e uma pasta sincronizada os enviaria de novo.
6. **As pastas usadas antes também são limpas.** Os Backups de uma pasta trocada ficam lá e não entram mais no rodízio. O app passa a guardar as pastas anteriores (migração Platform v10) e as limpa junto com a atual e a padrão. Uma pasta fora do ar, como um pendrive desconectado, espera a volta sem virar falha.

Uma cópia que não pôde ser limpa aparece em Hoje com o caminho, não impede as outras e é tentada de novo no Sync seguinte. Um arquivo danificado fica como está: o app não o apaga, porque pode ser o que sobrou de um banco que não abre, e diz ao Fernando para apagá-lo se não precisar.

O banco vivo passa a usar `secure_delete`, para o que é apagado ser sobrescrito em vez de só liberado.

## Considered Options

- **Deixar sair pelo rodízio:** nenhum risco para os arquivos, mas o prazo que o Fernando escolhe não valeria para os Backups.
- **Apagar os Backups com dados vencidos:** simples, mas todo Backup com mais dias que o prazo sumiria, e com ele o histórico que serve para restaurar.
- **Cifrar os dados do comprador e jogar fora a chave no vencimento:** apagaria em todas as cópias de uma vez, inclusive nas exportadas, mas exige uma chave por Order fora do banco, e um Backup levado a outro computador perderia os dados ainda no prazo.
- **Gravar os Backups sem os dados do comprador:** nada a limpar, mas um Restore perderia o endereço dos Orders ainda por despachar.

## Consequences

- Um arquivo exportado para onde o Fernando escolheu não é limpo: o app não sabe onde ele está nem é dono dele. O mesmo vale para uma pasta trocada antes desta versão, se não for a padrão.
- Restaurar um Backup traz os Orders vencidos sem os dados do comprador, marcados como apagados.
- Um serviço que guarda versões antigas dos arquivos (OneDrive, por exemplo) pode manter a versão de antes da limpeza pelo prazo dele.
- Outro módulo com dado que vence declara a sua `Erasure` e entra na mesma limpeza.
- Sem dependência nova nem aresta nova no teste de arquitetura.
