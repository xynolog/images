//! Giving a resource its text, where its bytes are not its text: a PDF's is
//! made of its bytes and added to the resource as one of its files
//! (WORKER-SERVICE.md § Giving a resource its text).
//!
//! It is made in one way, whoever wants it ([`Giving`]): a `yield` job that
//! does nothing else ([`give_text`]), and one that has just made the PDF
//! (`generation`). No model is asked.
//!
//! A job for a text is about the content the resource has as the job reads
//! it. What the record says of the resource is read first, and may leave
//! nothing to do. Its bytes are then those of a content the record has, or
//! none of them are read for their text. From there the job goes on to its
//! end, whatever the resource is given meanwhile.
//!
//! A stop that somebody asked for ends such a job after the page being read,
//! and before anything is added. Once the text is sent, the job runs to its
//! end.

use futures::TryStreamExt;
use sha2::{Digest, Sha256};
use std::io::Error;
use xynolog::anchored_text::anchored_text_checksum;
use xynolog::claims::HeldYieldJob;
use xynolog::client::XynologClient;
use xynolog::errors::{TransportError, TransportErrorCode, XynologError};
use xynolog::media_types::base_media_type;
use xynolog::prelude::{BrowseNamespace, YieldNamespace};
use xynolog::resources::primary_representation;
use xynolog::service_texts::{
    worker_messages_errors_document_overdue, worker_messages_errors_reader_ended_again,
    worker_messages_errors_reader_unstarted, worker_messages_job_yield,
};
use xynolog::types::{
    AnchoredTextJobDone, AnchoredTextJobDoneAnchoredText as Became, AnchoredTextJobParams,
    ExtractionDeclined, ExtractionDeclinedReason, ExtractionOutcome, HeldJobRecord, JobDeclined,
    JobProgressAnalyzing, JobProgressLoading, JobProgressMessage, PutAnchoredTextRequest,
    Representation, ResourceId, YieldJobResult, byte_source_of,
};
use xynolog_logging::chain;
use xynolog_pdf_text::extraction::{
    Awaiting, Extraction, ExtractionFailed, LARGEST_PDF_BYTES, ReadsPdfs,
};
use xynolog_pdf_text::packed::packed;
use xynolog_pdf_text::pdf_file::{ArrivingPdf, PdfFile};

use crate::failure::{PassingJobError, WorkError};
use crate::instrument::of_programs;
use crate::reports::{Reports, report, reported, reports};
use crate::said;
use crate::source::{declined_as, described};
use crate::work::{Ended, Stood};

/// A content whose text is to be made. It is held in a file, and not in memory:
/// each knowledge base may have one, and each may wait for its turn to be read.
pub(crate) struct Content {
    pub(crate) checksum: String,
    /// None where it is larger than what is read for a text.
    pdf: Option<PdfFile>,
}

impl Content {
    /// The content that `bytes` are, however many there are.
    pub(crate) async fn of(bytes: &[u8]) -> Result<Content, Error> {
        Ok(Content {
            checksum: hexadecimal(Sha256::digest(bytes)),
            pdf: Some(PdfFile::of(bytes).await?),
        })
    }
}

/// A checksum as a representation states it.
pub(crate) fn hexadecimal(digest: impl AsRef<[u8]>) -> String {
    let digits = digest.as_ref().iter();
    digits.map(|byte| format!("{byte:02x}")).collect()
}

/// The making of a resource's text, by the job that makes it.
pub(crate) struct Giving<'a> {
    pub(crate) client: &'a XynologClient,
    pub(crate) readers: &'a dyn ReadsPdfs,
    pub(crate) record: &'a HeldJobRecord,
    /// Told once the text is sent.
    pub(crate) stood: &'a Stood,
    pub(crate) resource_id: &'a ResourceId,
}

/// What came of making a text.
pub(crate) enum Given {
    /// It is the resource's: a text, or why there is none.
    Added(ExtractionOutcome),
    /// Somebody else had added one of the same content.
    AlreadyThere,
    /// Nobody waited for it any longer, and nothing was added.
    LeftOff,
}

/// Why nothing was added. None of it says anything of the content.
#[derive(Debug)]
pub(crate) enum NotGiven {
    Unread(ExtractionFailed),
    Unadded(TransportError),
}

impl Giving<'_> {
    /// Reads `content` while it is awaited, and adds what it comes to, in
    /// place of the text `replaces` names. `language` is the tag the resource
    /// states of it, if any.
    pub(crate) async fn text(
        &self,
        content: Content,
        language: Option<&str>,
        replaces: Option<String>,
        awaiting: &dyn Awaiting,
    ) -> Result<Given, NotGiven> {
        let extraction = match content.pdf {
            Some(pdf) => self.readers.extract(pdf, language, awaiting).await,
            None => Ok(Extraction::Read {
                outcome: ExtractionOutcome::ExtractionDeclined(ExtractionDeclined::new(
                    ExtractionDeclinedReason::TooLarge,
                )),
                read_with: Vec::new(),
            }),
        };
        let Extraction::Read { outcome, read_with } = extraction.map_err(NotGiven::Unread)? else {
            return Ok(Given::LeftOff);
        };
        if !awaiting.still_waits() {
            return Ok(Given::LeftOff);
        }
        let file = serde_json::to_vec(&packed(&outcome)).expect("a text is written");
        let request = PutAnchoredTextRequest {
            instrument: (!read_with.is_empty()).then(|| of_programs(read_with)),
            job_id: Some(self.record.job_id.clone()),
            attempt: Some(self.record.attempt),
            replaces,
            ..PutAnchoredTextRequest::new(byte_source_of(file), content.checksum)
        };
        self.stood.sending();
        let adding = self.client.yield_.anchored_text(self.resource_id, request);
        match adding.await {
            Ok(_) => Ok(Given::Added(outcome)),
            Err(refused) if refused.code == TransportErrorCode::Conflict => Ok(Given::AlreadyThere),
            Err(refused) => Err(NotGiven::Unadded(refused)),
        }
    }

    /// What a content comes to that was not written to its file: what opens a
    /// PDF has none to open, and nothing is known of the content.
    pub(crate) fn unwritten(&self, error: Error) -> ExtractionFailed {
        ExtractionFailed::Unstarted {
            program: self.readers.reader(),
            why: format!("the document was not written to a file: {error}"),
        }
    }

    /// Says that `program` ended early, as `why` says.
    pub(crate) fn say_ended_early(&self, program: &str, why: &str) {
        said::reader_ended(&self.record.job_id, self.resource_id, program, why).write();
    }
}

/// Does `job`, whose params are `params`: gives its resource its text, with
/// what `readers` read of its bytes, and answers what became of it. `stood` is
/// told once the text is sent.
///
/// Every report made has been taken by the time this answers.
pub async fn give_text(
    client: &XynologClient,
    job: &HeldYieldJob,
    params: &AnchoredTextJobParams,
    stood: &Stood,
    readers: &dyn ReadsPdfs,
) -> Result<Ended<YieldJobResult>, WorkError> {
    let (reports, told) = reports();
    let record = job.record();
    let doing = GivingText {
        giving: Giving {
            client,
            readers,
            record,
            stood,
            resource_id: &record.resource_id,
        },
        job,
        params,
        reports,
    };
    reported(job, told, doing.done()).await
}

/// A job for a text, being done.
struct GivingText<'a> {
    giving: Giving<'a>,
    job: &'a HeldYieldJob,
    params: &'a AnchoredTextJobParams,
    reports: Reports,
}

/// A display that is to be given a text, as the record has it.
struct Wanted {
    checksum: String,
    /// The tag of the language it is in, which its images are read in.
    language: Option<String>,
    /// The text it has, which the new one is in place of.
    text: Option<String>,
}

/// What the record says of the resource of a job for a text.
enum Looked {
    Wanting(Wanted),
    /// There is nothing to do, and of which content that is said, where the
    /// record names one.
    Nothing(Became, Option<String>),
}

impl GivingText<'_> {
    /// Does it, and with that makes no more reports.
    async fn done(self) -> Result<Ended<YieldJobResult>, WorkError> {
        let wanted = match self.looked().await? {
            Looked::Wanting(wanted) => wanted,
            Looked::Nothing(became, content) => return Ok(ended_as(became, content)),
        };
        if !self.still_waits() {
            return Ok(Ended::Released(Vec::new()));
        }
        let loading = JobProgressLoading::new();
        self.reports.say(report(
            10.0,
            JobProgressMessage::JobProgressLoading(loading),
        ));
        self.reports.while_awaiting(self.given(wanted)).await
    }

    /// Gives the text of the display, which was `wanted` as the record had it.
    async fn given(&self, mut wanted: Wanted) -> Result<Ended<YieldJobResult>, WorkError> {
        let content = self.displayed().await?;
        let read = content.checksum.clone();
        if wanted.checksum != read {
            // It was given other content since, or its file was written to and the record has yet to say so.
            wanted = match self.looked().await? {
                Looked::Nothing(became, _) => return Ok(ended_as(became, Some(read))),
                Looked::Wanting(now) if now.checksum == read => now,
                Looked::Wanting(_) => return Ok(ended_as(Became::ContentUnrecorded, None)),
            };
        }
        let language = wanted.language.as_deref();
        let giving = self.giving.text(content, language, wanted.text, self);
        match giving.await {
            Ok(Given::Added(ExtractionOutcome::ExtractedText(_))) => {
                Ok(ended_as(Became::Added, Some(read)))
            }
            Ok(Given::Added(ExtractionOutcome::ExtractionDeclined(extraction))) => {
                Ok(Ended::Completed(YieldJobResult::JobDeclined(JobDeclined {
                    content_checksum: Some(read),
                    ..JobDeclined::new(declined_as(extraction.declined))
                })))
            }
            Ok(Given::AlreadyThere) => Ok(ended_as(Became::AlreadyThere, Some(read))),
            Ok(Given::LeftOff) => Ok(Ended::Released(Vec::new())),
            Err(why) => Err(self.failed(why)),
        }
    }

    /// The content that the display has now, written to its file as it comes.
    /// Past the most that is read for a text, it is read for its checksum, and
    /// nothing of it is kept.
    async fn displayed(&self) -> Result<Content, WorkError> {
        let Giving {
            client,
            resource_id,
            ..
        } = self.giving;
        let unwritten = |error| self.failed(NotGiven::Unread(self.giving.unwritten(error)));
        let display = client
            .browse
            .resource_representation_stream(resource_id, None)
            .await?;
        let mut arriving = display.stream;
        let mut digest = Sha256::new();
        let mut held = Some(ArrivingPdf::begun().await.map_err(unwritten)?);
        while let Some(some) = arriving.try_next().await.map_err(XynologError::from)? {
            digest.update(&some);
            held = held.filter(|pdf| pdf.length() + some.len() <= LARGEST_PDF_BYTES);
            if let Some(pdf) = &mut held {
                pdf.add(&some).await.map_err(unwritten)?;
            }
        }
        let pdf = match held {
            Some(pdf) => Some(pdf.whole().await.map_err(unwritten)?),
            None => None,
        };
        Ok(Content {
            checksum: hexadecimal(digest.finalize()),
            pdf,
        })
    }

    /// The job's failure, for why nothing was added.
    fn failed(&self, why: NotGiven) -> WorkError {
        WorkError::Passing(PassingJobError::new(self.words_of(why)))
    }

    /// What the record says of the resource now.
    async fn looked(&self) -> Result<Looked, WorkError> {
        let resource = described(self.giving.client, self.giving.resource_id).await?;
        let display = primary_representation(&resource);
        let is_wanted = |display: &&Representation| {
            base_media_type(&display.media_type) == self.params.media_type.as_str()
        };
        let Some(wanted) = display.filter(is_wanted) else {
            let checksum = display.map(|display| display.checksum.clone());
            return Ok(Looked::Nothing(Became::OtherMediaType, checksum));
        };
        let checksum = wanted.checksum.clone();
        let text = anchored_text_checksum(&resource).ok().map(str::to_owned);
        Ok(if text.is_some() && text != self.params.replaces {
            Looked::Nothing(Became::AlreadyThere, Some(checksum))
        } else {
            Looked::Wanting(Wanted {
                checksum,
                language: wanted.language.clone(),
                text,
            })
        })
    }

    /// Why the job failed, in the words its failure is reported in.
    fn words_of(&self, why: NotGiven) -> String {
        let job = worker_messages_job_yield(self.params.yields.as_str());
        let resource_id = self.giving.resource_id.as_str();
        match why {
            NotGiven::Unread(ExtractionFailed::Unstarted { program, why }) => {
                worker_messages_errors_reader_unstarted(&job, resource_id, program, &why)
            }
            NotGiven::Unread(ExtractionFailed::EndedAgain { program, why }) => {
                worker_messages_errors_reader_ended_again(&job, resource_id, program, &why)
            }
            NotGiven::Unread(ExtractionFailed::Overdue { pages }) => {
                worker_messages_errors_document_overdue(&job, resource_id, &pages.to_string())
            }
            NotGiven::Unadded(refused) => chain(&refused),
        }
    }
}

/// The document is awaited until the job is to stop.
impl Awaiting for GivingText<'_> {
    fn still_waits(&self) -> bool {
        !*self.job.cancelled().borrow()
    }

    fn page_read(&self, read: u64, pages: u64) {
        let analyzing = JobProgressAnalyzing::new();
        self.reports.say(report(
            (10 + 85 * read / pages) as f64,
            JobProgressMessage::JobProgressAnalyzing(analyzing),
        ));
    }

    fn ended_early(&self, program: &str, why: &str) {
        self.giving.say_ended_early(program, why);
    }
}

/// The job is done: what `became` of the text, and of which content that is
/// said.
fn ended_as(became: Became, content_checksum: Option<String>) -> Ended<YieldJobResult> {
    Ended::Completed(YieldJobResult::AnchoredTextJobDone(AnchoredTextJobDone {
        content_checksum,
        ..AnchoredTextJobDone::new(became)
    }))
}
