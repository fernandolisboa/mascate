# Respostas da API da Anthropic (da documentação)

Estes arquivos **não** foram gravados com uma chave real: os testes não fazem chamadas pagas. Seguem
a documentação da Messages API (`POST /v1/messages`, versão `2023-06-01`), as saídas estruturadas
(`output_config.format` com `json_schema`) e a referência de erros, consultadas em 05/10/2026. O
regression pass da fase 1 (#37) confere com uma chave real.

| Arquivo | Recurso | Origem |
|---|---|---|
| `message-copy.json` | `POST /v1/messages` respondido: um bloco `thinking` vazio (o padrão `display: "omitted"`) e o bloco `text` com o JSON do esquema (`title`, `description`), `stop_reason` `end_turn` | Messages API; Structured outputs |
| `message-pitch.json` | o mesmo para a chamada de um Offer Post (#182): o bloco `text` com o JSON do esquema `{pitch}` | Messages API; Structured outputs |
| `message-producer-asks.json` | o mesmo para o que um produtor pede (#245): `{asks: [{kind, text, excerpt}]}`. Um `kind` vem em outra caixa, como a documentação avisa que pode acontecer com `enum`, e um item traz um trecho que não está no texto (consultado em 27/12/2026) | Messages API; Structured outputs |
| `message-affiliation-request.json` | o mesmo para os textos de um Affiliation Request (#245): `{message, plan, posts}` | Messages API; Structured outputs |
| `message-refusal.json` | o mesmo, recusado pelo classificador de segurança: HTTP 200, `stop_reason` `refusal`, `stop_details` | Refusals and fallback |
| `message-max-tokens.json` | a resposta cortada em `max_tokens`, com o JSON pela metade | Messages API |
| `message-schema-enforcement-failed.json` | Opus 5.6 e Sonnet 5.6: HTTP 200 com `stop_reason` `schema_enforcement_failed`; o conteúdo pode vir vazio, cortado ou parecer completo e é sempre descartado (consultado em 22/12/2026) | Structured outputs; guia de migração do Sonnet 5.6 |
| `error-400.json` | `invalid_request_error` | Errors |
| `error-401.json` | `authentication_error` (chave errada ou revogada) | Errors |
| `error-404-model.json` | `not_found_error` de um modelo que não existe ou a organização não usa | Errors |
| `error-429.json` | `rate_limit_error` | Errors |
| `error-529.json` | `overloaded_error` | Errors |

Como o app chama a API:

- `POST {API}/v1/messages` com os cabeçalhos `x-api-key`, `anthropic-version: 2023-06-01` e
  `Content-Type: application/json`, sem streaming, `max_tokens` 16000.
- O corpo leva `model` (o das Configurações, padrão `claude-sonnet-5-6`), `system` com as regras do
  anúncio, uma mensagem `user` com os dados do produto e `output_config.format` com o esquema
  `{title, description}` (`additionalProperties: false`), ou `{pitch}` quando o pedido é a chamada de
  um Offer Post (#182, `system` com as regras da chamada), `{asks}` na leitura do texto do produtor e
  `{message, plan, posts}` nos textos do pedido (#245). `minItems` só aceita 0 ou 1 e não há
  `maxLength`, então quantidade e tamanho são conferidos pelo app. `thinking` e `effort` ficam no padrão do
  modelo, para qualquer modelo atual aceitar o mesmo corpo.
- 429, 529 e outros 5xx, e falha de rede, são tentados de novo depois de 2, 4 e 8 segundos. 401 é
  chave não aceita; 400, 402, 403, 404 e os outros 4xx são recusas com o texto de `error.message`.
  `stop_reason` `refusal` é recusa; `max_tokens` e `schema_enforcement_failed` são falhas, sem
  nova tentativa.

Inventados ou completados (conferir no regression pass):

- Ids, `request_id`, assinatura do bloco `thinking`, contagem de tokens e o texto do anúncio, da
  chamada e do pedido de afiliação.
- Se `claude-sonnet-5-6` aceita `output_config.format` sem `effort` nem `thinking` e quanto tempo
  leva uma resposta com o pensamento adaptativo no padrão; quanto leva uma chamada (#116).
