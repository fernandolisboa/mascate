//! How a post, what is wrong with it and where it goes read to the owner.

use mascate_affiliate::AffiliatePlatform;
use mascate_marketing::{
    ChannelKind, DestinationLimit, INSTAGRAM_POSTS_PER_DAY, LATE_AFTER_MINUTES,
    PINTEREST_POSTS_PER_DAY, POST_PITCH, POST_VARIABLES, PRICE_KEEPS_HOURS, PitchError,
    PitchProblem, PostError, PostProblem, PostStatus, PublishRequest,
};

use crate::failures;
use crate::listing_copy::writer_failure;
use crate::post_destinations;
use crate::post_queue::post_time;
use crate::result_promises::promise_text;

pub(crate) fn post_failure(error: &PostError) -> String {
    match error {
        PostError::Blocked(problems) => problems
            .iter()
            .map(problem_text)
            .collect::<Vec<_>>()
            .join(" "),
        PostError::UnknownVariable(variable) => format!(
            "O modelo usa {variable}, que o app não preenche. Use {}.",
            template_variables()
        ),
        PostError::TemplateWithoutLink => {
            "O modelo precisa de {link}: o post sem o link de afiliado não rende comissão.".into()
        }
        PostError::NoSuchChannel => "O canal deste post foi apagado em Divulgação.".into(),
        PostError::NotFound => "Esse post mudou; a lista foi atualizada.".into(),
        PostError::NoDestination => "Só posts de um canal do Telegram, do Pinterest ou do \
                                     Instagram saem pelo app; para os outros canais, copie o \
                                     texto."
            .into(),
        PostError::NoChat => "Informe o chat do canal do Telegram em Canais de divulgação, em \
                              Editar, para publicar por ele."
            .into(),
        PostError::NoBoard => "Escolha a pasta do canal do Pinterest em Canais de divulgação, \
                               em Pasta, para publicar nele."
            .into(),
        PostError::WrongStatus(PostStatus::Sent) => "Esse post já foi publicado.".into(),
        PostError::WrongStatus(PostStatus::Sending) => "Esse post está saindo agora.".into(),
        PostError::WrongStatus(PostStatus::Unconfirmed) => "Esse post pode ter saído: confira o \
                                                            canal e use Marcar como publicado ou \
                                                            Publicar de novo."
            .into(),
        PostError::WrongStatus(PostStatus::PriceExpired) | PostError::OldPrice => format!(
            "O preço deste post foi visto há mais de {PRICE_KEEPS_HOURS} horas, mais do que o \
             programa deixa guardar. Abra o post, digite o preço de agora e gere o texto de novo."
        ),
        PostError::WrongStatus(
            PostStatus::Draft | PostStatus::Scheduled | PostStatus::Late | PostStatus::Failed,
        )
        | PostError::Changed => {
            "O post mudou depois que você conferiu, e nada saiu. Confira de novo e publique.".into()
        }
        PostError::PastTime => "Esse horário já passou: escolha um dia e hora à frente.".into(),
        PostError::TimeTaken => {
            "Outro post deste canal já está agendado nesse horário: escolha outro.".into()
        }
        PostError::NoPostingTimes => "Este canal não tem horários de publicação: escolha dia e \
                                      hora, ou defina os horários do canal em Canais de \
                                      divulgação."
            .into(),
        PostError::FateUnread(why) => failures::technical("Não consegui conferir o post", why),
        PostError::Unreadable(_) | PostError::Sql(_) => {
            failures::technical("Não consegui ler ou gravar os posts no banco", error)
        }
    }
}

/// Every variable a post template takes, as the owner reads them:
/// `{produto}, {chamada}, … e {hora_do_preco}`.
pub(crate) fn template_variables() -> String {
    let (last, others) = POST_VARIABLES
        .split_last()
        .expect("a template takes variables");
    format!("{} e {last}", others.join(", "))
}

/// Why the Pitch was not written, as the owner reads it.
pub(super) fn pitch_failure(error: &PitchError) -> String {
    match error {
        PitchError::NoPitchLine => format!(
            "O modelo deste canal não tem {POST_PITCH}. Ponha {POST_PITCH} numa linha do modelo, \
             em Canais de divulgação, para a IA escrever a chamada."
        ),
        PitchError::Writer(error) => writer_failure(error),
        PitchError::Rejected(problems) => format!(
            "A chamada veio fora das regras duas vezes ({}), então o post ficou como estava. \
             Escreva de novo ou à mão.",
            problems
                .iter()
                .map(PitchProblem::describe)
                .collect::<Vec<_>>()
                .join("; ")
        ),
        PitchError::Post(error) => post_failure(error),
    }
}

/// What happens to an Instagram post's text, said before it goes out.
pub(super) const INSTAGRAM_CAPTION: &str = "O texto vira a legenda do post, uma vez, e o post fica na sua \
                                 conta: o app não apaga posts. No Instagram o link na legenda \
                                 não é clicável: quem vê precisa copiar e colar no navegador.";

/// A problem of the post, as the owner reads it.
pub(crate) fn problem_text(problem: &PostProblem) -> String {
    match problem {
        PostProblem::NoLink => {
            "O texto perdeu o link de afiliado; sem ele o post não salva.".into()
        }
        PostProblem::TooLong {
            units,
            limit,
            caption: true,
        } => format!(
            "Com foto, o texto vai como legenda, que aceita até {limit} caracteres, e ele tem \
             {units}. Encurte o texto ou tire a foto."
        ),
        PostProblem::TooLong { units, limit, .. } => format!(
            "Este canal aceita até {limit} caracteres, e o texto tem {units}. Encurte o texto."
        ),
        PostProblem::NoImage => {
            "Este canal só publica post com foto: escolha uma foto do produto.".into()
        }
        PostProblem::FolderPhoto => "O Instagram busca a foto num endereço da internet, e esta \
                                     está na pasta do produto: escolha a foto da plataforma \
                                     (Link da imagem) para publicar pelo app, ou copie o texto e \
                                     poste à mão com esta foto."
            .into(),
        PostProblem::TooManyHashtags { count, limit } => format!(
            "O texto tem {count} hashtags, e o Instagram aceita até {limit}, contando o #publi. \
             Tire algumas."
        ),
        PostProblem::TooManyMentions { count, limit } => format!(
            "O texto marca {count} perfis com @, e o Instagram aceita até {limit}. Tire algumas \
             marcações."
        ),
        PostProblem::NoDisclosure => "O texto ficou sem a identificação de publicidade (#publi). \
                                      Post de afiliado é publicidade, e o CONAR pede que isso \
                                      fique claro."
            .into(),
        PostProblem::NoPriceTime => "O preço ficou sem a data e a hora em que foi visto, que este \
                                     programa exige."
            .into(),
        PostProblem::NoPriceNotice => "O texto ficou sem o aviso de que preço e disponibilidade \
                                       podem mudar, que este programa exige."
            .into(),
        PostProblem::Contact(contact) => format!(
            "O texto tem {}, e este programa proíbe esse contato ou ainda não tem os termos lidos.",
            contact.name()
        ),
        PostProblem::Promise(promise) => promise_text(promise),
    }
}

/// Where a confirmed post goes, as the confirmation names it: "em Canal
/// (@chat)", or the connected account on Instagram.
pub(super) fn where_it_goes(request: &PublishRequest) -> String {
    if request.kind() == ChannelKind::Instagram {
        format!("em {}, na conta do Instagram conectada", request.channel())
    } else {
        format!("em {} ({})", request.channel(), request.place())
    }
}

/// Whose offer a confirmed post carries: "Oferta da plataforma Hotmart."
pub(super) fn offer_line(platform: &str) -> String {
    format!("Oferta da plataforma {platform}.")
}

/// The affiliate Platform a post names, for a post whose link was deleted.
pub(super) fn named_platform(name: &str) -> Option<AffiliatePlatform> {
    AffiliatePlatform::ALL
        .into_iter()
        .find(|platform| platform.name() == name)
}

/// What a Pin carries besides the text and the photo.
pub(super) fn pin_detail(request: &PublishRequest) -> Option<String> {
    (request.kind() == ChannelKind::Pinterest).then(|| {
        format!(
            "Pin na pasta {}, com o título \"{}\" e o link {}",
            request.place(),
            request.title(),
            request.link()
        )
    })
}

/// How the destination of `kind` limits the posts the queue sends it.
pub(super) fn limit_note(kind: ChannelKind) -> Option<String> {
    match kind {
        ChannelKind::Instagram => Some(format!(
            "O Instagram aceita até {INSTAGRAM_POSTS_PER_DAY} posts pelo app em 24 horas: com a \
             cota usada, o post espera na fila, sem chamar o Instagram, até abrir espaço."
        )),
        ChannelKind::Pinterest => Some(format!(
            "O app cria até {PINTEREST_POSTS_PER_DAY} Pins em 24 horas, dentro do limite do \
             Pinterest; no limite, ou com o Pinterest pedindo para esperar, o Pin espera na fila."
        )),
        _ => None,
    }
}

/// A destination at its limit, as the queue tells it.
pub(super) fn limit_text(limit: &DestinationLimit) -> String {
    let name = post_destinations::destination_name(limit.kind).unwrap_or("O canal");
    format!(
        "{name} está no limite de posts: os agendados para ele esperam na fila, sem chamar o \
         {name}, até {}. Os que passarem de {LATE_AFTER_MINUTES} minutos da hora esperam você.",
        post_time(limit.until)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A post whose link was deleted still shows in its Platform's context.
    #[test]
    fn a_post_s_named_platform_reads_back() {
        for platform in AffiliatePlatform::ALL {
            assert_eq!(named_platform(platform.name()), Some(platform));
        }
        assert_eq!(named_platform("Tudo"), None);
    }
}
