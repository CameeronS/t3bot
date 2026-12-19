//! Has a short conversation with the real T3 Code, to check what no stand-in can.
//!
//!     cargo run --example live -- FOLDER            through the `t3` command
//!     cargo run --example live -- FOLDER connect    through a direct connection, approved in the browser
//!
//! It makes a project and a thread for FOLDER in T3 Code. Delete them there afterwards.

use std::{env, path::PathBuf, process::Command, time::Instant};

use t3bot_core::{
    Error, Result,
    brain::{Brain, Context, Event, Input, Interruption},
    brain_model::BrainModel,
    chat_image::ChatImage,
    client::T3Client,
    connection::T3Connection,
    lean_workspace,
    overview::Overview,
    place, sign_in,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let folder = PathBuf::from(env::args().nth(1).expect("a folder for the bot"));
    let mut client = T3Client::new(None)?;
    println!("{client:?}");
    let (mut overview, mut server) = (None, None);
    if env::args().nth(2).as_deref() == Some("connect") {
        let found = sign_in::local_server(&place::t3_home()).ok_or_else(|| Error::Other("T3 Code isn't running.".into()))?;
        let show = |page: &url::Url| {
            let open = if cfg!(windows) { "explorer" } else { "open" };
            Command::new(open).arg(page.as_str()).status().expect("a browser");
        };
        let file = folder.join("sign-in.json");
        sign_in::run(&found, show).await?.save(&file)?;
        client.connection = sign_in::T3Credential::load(&file).and_then(|saved| saved.connection());
        std::fs::remove_file(file).expect("to leave no sign-in behind");
        server = Some(found);
        let known = Overview::new(client.connection.clone().expect("a connection"));
        known.refresh();
        overview = known.report(std::time::Duration::from_secs(5)).await;
        println!(
            "overview: {} lines, {} threads",
            overview.iter().flat_map(|it| it.text.lines()).count(),
            known.contacts().len()
        );
    }

    let models = BrainModel::available(&place::t3_home().join("caches"));
    let model = BrainModel::preferred(&models, None).expect("a model").clone();
    println!("{} models, using {}", models.len(), model.id());
    lean_workspace::prepare(&folder, &place::home()).expect("a folder to work in");
    let make = |client: &T3Client, thread: Option<String>, taught: Option<String>| {
        Brain::new(client.clone(), model.clone(), thread, taught, "T3Bot Rust check", "", folder.clone())
    };
    let brain = make(&client, None, None);
    let start = Instant::now();
    let thread = brain.prepare().await?;
    println!("thread {thread} ready after {:.1?}", start.elapsed());
    for words in ["Say hello and count to three, in two sentences.", "Change your name to Fox."] {
        let start = Instant::now();
        let context = Context { overview: overview.as_ref(), ..Context::default() };
        let done = brain.ask(words, &Input::Spoken, context, |event| println!("  {:.1?} {event:?}", start.elapsed())).await?;
        println!("  {:.1?} {:?} {:?}", start.elapsed(), done.ending, done.orders);
    }
    let (heard, hears) = tokio::sync::oneshot::channel();
    let mut heard = Some(heard);
    let start = Instant::now();
    let first = |event| {
        if let (Event::Sentence(_), Some(heard)) = (event, heard.take()) {
            _ = heard.send(())
        }
    };
    tokio::select! {
        done = brain.ask("Tell me a story of three hundred words about a ship.", &Input::Spoken, Context::default(), first) =>
            println!("it finished before it could be talked over: {:?}", done?.ending),
        _ = hears => println!("talking over it after {:.1?}", start.elapsed()),
    }
    let interruption = Some(Interruption::TalkedOver { heard: "Once upon a time.".into() });
    let start = Instant::now();
    let done = brain.ask("Stop. Just say okay.", &Input::Spoken, Context { interruption, ..Context::default() }, |_| ()).await?;
    println!("  {:.1?} {:?} {:?}", start.elapsed(), done.ending, done.speech());
    if let Some(server) = server {
        let mut red = std::io::Cursor::new(vec![]);
        let square = image::RgbImage::from_pixel(64, 64, image::Rgb([220, 20, 20]));
        square.write_to(&mut red, image::ImageFormat::Png).expect("a picture");
        let input = Input::Typed(vec![ChatImage::new(red.get_ref(), "square.png")?]);
        let done = brain.ask("What color is this square? One word.", &input, Context::default(), |_| ()).await?;
        println!("image: {}", done.speech());

        let mut signed_out = client.clone();
        signed_out.connection = Some(T3Connection::new(&server, "not a sign-in"));
        println!("with a sign-in that ran out: {:?}", make(&signed_out, Some(thread.clone()), brain.taught()).prepare().await);
    }
    let again = make(&client, Some(thread.clone()), brain.taught());
    println!("after a restart it's the same thread: {}", again.prepare().await? == thread);
    for line in again.history().await? {
        let images = if line.image_count > 0 { format!(" [{} image]", line.image_count) } else { String::new() };
        println!(
            "{}: {}{images}",
            if line.kind == t3bot_core::brain::Kind::User { "user" } else { "bot" },
            line.text.chars().take(160).collect::<String>()
        );
    }
    Ok(())
}
