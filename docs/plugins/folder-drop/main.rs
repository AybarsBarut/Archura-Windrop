// SPDX-License-Identifier: GPL-2.0-only
//! A local NPP transport: no network or interpreter needed.
use windrop_transfer::atomic::AtomicTempFile;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};

fn emit(msg: Value) {
    println!("{msg}")
}

fn copy(
    src: &Path,
    dir: &Path,
    stop: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> io::Result<PathBuf> {
    let meta = fs::symlink_metadata(src)?;
    if !meta.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut file = File::open(src)?;
    let mut temp = AtomicTempFile::new(dir, meta.len(), false)?;
    let mut bytes = [0; 65536];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = file.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        temp.write_all(&bytes[..n])?;
        progress(n as u64)
    }
    if temp.bytes_written() != meta.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    temp.commit(&src.file_name().unwrap().to_string_lossy())
}

fn transfer(
    id: &str,
    files: &[PathBuf],
    dir: &Path,
    stop: &AtomicBool,
    receive: bool,
) -> io::Result<()> {
    if files.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    fs::create_dir_all(dir)?;
    let total = files
        .iter()
        .try_fold(0u64, |sum, f| fs::metadata(f).map(|meta| sum + meta.len()))?;
    let mut done = 0;
    let mut progress = |n: u64| {
        done += n;
        emit(if receive {
            json!({"event":"incoming","id":id,"done":done,"total":total})
        } else {
            json!({"event":"send","state":"sending","id":id,"done":done,"total":total})
        })
    };
    progress(0);
    let mut names = vec![];
    for file in files {
        let path = copy(file, dir, stop, &mut progress)?;
        names.push(path.file_name().unwrap().to_string_lossy().into_owned());
        if receive {
            if let Err(e) = fs::remove_file(file) {
                eprintln!("cannot clear inbox: {e}")
            }
        }
    }
    emit(if receive {
        json!({"event":"stored","id":id,"names":names})
    } else {
        json!({"event":"send","id":id,"state":"sent"})
    });
    Ok(())
}

fn main() -> io::Result<()> {
    let arg = |k: &str| {
        std::env::args()
            .skip_while(|a| a != k)
            .nth(1)
            .map(PathBuf::from)
            .ok_or(io::ErrorKind::InvalidInput)
    };
    let data = arg("--data")?;
    let save = arg("--folder")?;
    let inbox = data.join("inbox");
    fs::create_dir_all(&inbox)?;
    let mut outbox = data.join("outbox");
    let mut notify = true;
    let mut seq = 0u64;
    let mut seen = HashSet::new();
    let mut pending = HashMap::<String, PathBuf>::new();
    let mut jobs = HashMap::<String, (Arc<AtomicBool>, thread::JoinHandle<()>)>::new();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(cmd) = serde_json::from_str::<Value>(&line) {
                if tx.send(cmd).is_err() {
                    break;
                }
            }
        }
    });
    let mut looking = false;
    loop {
        jobs.retain(|_, (_, job)| !job.is_finished());
        let cmd = match rx.recv_timeout(Duration::from_millis(400)) {
            Ok(v) => v,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                seen.retain(|p: &PathBuf| p.exists());
                for entry in fs::read_dir(&inbox)?.flatten() {
                    if !entry.file_type()?.is_file() || !seen.insert(entry.path()) {
                        continue;
                    }
                    let Ok(meta) = entry.metadata() else { continue };
                    seq += 1;
                    let id = format!("r{seq}");
                    emit(
                        json!({"event":"asked","id":id,"sender":"Inbox folder","model":"Folder Drop","waits":true,"total":meta.len(),"files":[{"name":entry.file_name().to_string_lossy(),"type":""}]}),
                    );
                    pending.insert(id, entry.path());
                }
                continue;
            }
        };
        let id = cmd["id"].as_str().unwrap_or_default().to_owned();
        match cmd["do"].as_str().unwrap_or_default() {
            "quit" => break,
            "config" => {
                let v = &cmd["values"];
                notify = v["notifySent"].as_bool().unwrap_or(true);
                outbox = v["outbox"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| data.join("outbox"));
                fs::create_dir_all(&outbox)?;
            }
            "look" => {
                let on = cmd["on"] == true;
                if looking != on {
                    emit(if on {
                        json!({"event":"peer","id":"outbox","name":"Outbox folder","model":"Folder Drop"})
                    } else {
                        json!({"event":"peer_gone","id":"outbox"})
                    });
                    looking = on;
                }
            }
            "cancel" => {
                if let Some((stop, _)) = jobs.get(&id) {
                    stop.store(true, Ordering::Relaxed)
                }
                if pending.remove(&id).is_some() {
                    emit(json!({"event":"lost","id":id,"reason":"cancelled"}))
                }
            }
            "send" | "answer" if !jobs.contains_key(&id) => {
                let receive = cmd["do"] == "answer";
                let (files, dir) = if receive {
                    let Some(path) = pending.remove(&id) else {
                        continue;
                    };
                    if cmd["accept"] != true {
                        emit(json!({"event":"lost","id":id,"reason":"declined"}));
                        continue;
                    }
                    (vec![path], save.clone())
                } else {
                    if cmd["peer"] != "outbox" {
                        emit(
                            json!({"event":"send","state":"failed","reason":"unknown device","id":id}),
                        );
                        continue;
                    }
                    (
                        serde_json::from_value(cmd["files"].clone()).unwrap_or_default(),
                        outbox.clone(),
                    )
                };
                seq += 1;
                let stop = Arc::new(AtomicBool::new(false));
                let flag = stop.clone();
                jobs.insert(id.clone(),(stop,thread::spawn(move||{
                    match transfer(&id,&files,&dir,&flag,receive){
                        Err(e) if receive=>emit(json!({"event":"lost","id":id,"reason":e.to_string()})),
                        Err(e)=>emit(json!({"event":"send","id":id,"state":if e.kind()==io::ErrorKind::Interrupted{"cancelled"}else{"failed"},"reason":e.to_string()})),
                        Ok(_) if !receive && notify=>emit(json!({"call":"notify","seq":seq,"title":"Folder Drop","text":format!("Copied {} file(s)",files.len())})),
                        _=>{}
                    }
                })));
            }
            _ => {}
        }
    }
    for (_, (stop, job)) in jobs {
        stop.store(true, Ordering::Relaxed);
        let _ = job.join();
    }
    Ok(())
}
