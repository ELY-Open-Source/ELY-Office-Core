use super::*;
use eoc_worker::Outcome;

#[test]
fn submitted_requests_keep_their_results_until_they_are_confirmed() {
    both(|trace| {
        trace.create(DOCX)?;
        let blank = trace.objects()?.len();
        let document = trace.document;
        let request = |revision, text: &str| Request {
            basis: Basis::revision(revision),
            view: None,
            command: paragraphs(&[text]),
        };
        let long = "long ".repeat(20_000);
        let mut tickets = Vec::new();
        for (revision, text) in [(0, "one"), (1, long.as_str()), (1, "late"), (2, "two")] {
            tickets.push(trace.host.submit(document, &request(revision, text))?);
        }
        // Waiting in another order changes nothing.
        for index in [3, 0, 2, 1] {
            let result = trace.host.wait(&tickets[index]);
            trace.note(&result);
            match result {
                Ok(update) => {
                    assert_eq!(update.version.revision, [1, 2, 0, 3][index]);
                    let Outcome::Finished(Ok(again)) = trace.host.outcome(&tickets[index])? else {
                        panic!("request {index}")
                    };
                    assert_eq!(*again, update);
                }
                Err(failure) => {
                    assert_eq!((index, failure.code), (2, ErrorCode::StaleRevision));
                    assert_eq!(failure.subject.document, Some(document));
                }
            }
        }
        trace.host.resend(&mut tickets[1])?;
        assert_eq!(trace.host.wait(&tickets[1])?.version.revision, 2);
        trace.revision = 3;
        let objects = trace.objects()?;
        assert_eq!(objects.len(), blank + 3);
        let text = trace.text(objects[blank + 1].id.into_target())?;
        assert!(text == long);
        for ticket in &tickets {
            trace.host.confirm(ticket)?;
            assert!(matches!(trace.host.outcome(ticket)?, Outcome::Unknown));
            let gone = trace.host.wait(ticket).unwrap_err();
            assert_eq!(gone.code, ErrorCode::CommitUnknown);
        }
        let missing = trace.host.submit(document + 9, &request(3, "x"));
        assert_eq!(missing.unwrap_err().code, ErrorCode::InvalidHandle);
        Ok(())
    });
}
