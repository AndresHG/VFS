//! trial convert ONNX ORT | trial cpu ORT IDS THREADS OUT | trial webgpu|directml ONNX IDS THREADS OUT
//! Same session options as the shipped worker (`vfs-semantic`, worker.rs). Writes the vectors
//! of the last output as raw f32 and prints time, CPU and private memory.

use std::{io::BufRead, io::Write, time::Instant};

use memmap2::Mmap;
use ort::environment::Environment;
use ort::memory::{AllocationDevice, AllocatorType, MemoryInfo, MemoryType};
use ort::session::builder::{AutoDevicePolicy, GraphOptimizationLevel, SessionBuilder};
use ort::session::{InMemorySession, Session, SessionInputValue};
use ort::value::Tensor;

type Error = Box<dyn std::error::Error>;

enum Loaded {
    Mapped(InMemorySession<'static>),
    File(Session),
}

/// Private memory now and at its peak (MB), and CPU seconds used.
#[cfg(unix)]
fn usage() -> (u64, u64, f64) {
    unsafe {
        let mut r: libc::rusage_info_v4 = std::mem::zeroed();
        libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, &mut r as *mut _ as *mut _);
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut u);
        let cpu = (u.ru_utime.tv_sec + u.ru_stime.tv_sec) as f64
            + (u.ru_utime.tv_usec + u.ru_stime.tv_usec) as f64 / 1e6;
        (r.ri_phys_footprint >> 20, r.ri_lifetime_max_phys_footprint >> 20, cpu)
    }
}

#[cfg(windows)]
fn usage() -> (u64, u64, f64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    unsafe {
        let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, size);
        let mut t: [FILETIME; 4] = std::mem::zeroed();
        let [a, b, k, u] = &mut t;
        GetProcessTimes(GetCurrentProcess(), a, b, k, u);
        let secs = |f: &FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7;
        // PagefileUsage is the process's private commit: mapped files do not count.
        (m.PagefileUsage as u64 >> 20, m.PeakPagefileUsage as u64 >> 20, secs(&t[2]) + secs(&t[3]))
    }
}

fn cpu_builder(env: &Environment, threads: usize) -> Result<SessionBuilder, Error> {
    let plain = MemoryInfo::new(AllocationDevice::CPU, 0, AllocatorType::Device, MemoryType::Default)?;
    Ok(SessionBuilder::new(env)?
        .with_auto_device(AutoDevicePolicy::PreferCPU)?
        .with_optimization_level(GraphOptimizationLevel::Level2)?
        .with_intra_threads(threads)?
        .with_inter_threads(1)?
        .with_allocator(plain)?
        .with_memory_pattern(false)?)
}

#[allow(unused_variables)]
fn gpu_session(env: &Environment, mode: &str, model: &str, threads: usize) -> Result<Session, Error> {
    #[allow(unused_mut)]
    let mut eps: Vec<ort::ep::ExecutionProviderDispatch> = vec![];
    #[cfg(feature = "webgpu")]
    if mode == "webgpu" {
        eps.push(ort::ep::WebGPU::default().build().error_on_failure());
    }
    #[cfg(feature = "directml")]
    if mode == "directml" {
        eps.push(ort::ep::DirectML::default().with_device_id(0).build().error_on_failure());
    }
    if eps.is_empty() {
        return Err(format!("this build has no {mode}").into());
    }
    Ok(SessionBuilder::new(env)?
        .with_intra_threads(threads)?
        .with_memory_pattern(false)?
        .with_execution_providers(eps)?
        .commit_from_file(model)?)
}

fn main() -> Result<(), Error> {
    let a: Vec<String> = std::env::args().collect();
    let env = ort::init().build()?;
    if a[1] == "convert" {
        cpu_builder(&env, 1)?
            .with_config_entry("session.save_model_format", "ORT")?
            .with_optimized_model_path(&a[3])?
            .commit_from_file(&a[2])?;
        println!("convert: peak {} MB", usage().1);
        return Ok(());
    }
    let rows: Vec<Vec<i64>> = std::io::BufReader::new(std::fs::File::open(&a[3])?)
        .lines()
        .map(|l| l.unwrap().split(' ').map(|x| x.parse().unwrap()).collect())
        .collect();
    let threads: usize = a[4].parse()?;
    let mut session = if a[1] == "cpu" {
        let file = std::fs::File::open(&a[2])?;
        let map: &'static Mmap = Box::leak(Box::new(unsafe { Mmap::map(&file) }?));
        Loaded::Mapped(cpu_builder(&env, threads)?.commit_from_memory_directly(map)?)
    } else {
        Loaded::File(gpu_session(&env, &a[1], &a[2], threads)?)
    };
    let names: Vec<String> = match &session {
        Loaded::Mapped(s) => s.inputs(),
        Loaded::File(s) => s.inputs(),
    }
    .iter().map(|i| i.name().to_string()).collect();
    let mut out = std::io::BufWriter::new(std::fs::File::create(&a[5])?);
    let mut embed = |r: &[i64], keep: bool| -> Result<(), Error> {
        let n = r.len();
        let mut inputs: Vec<(String, SessionInputValue)> = vec![];
        for k in &names {
            let v = match k.as_str() {
                "input_ids" => Tensor::from_array(([1, n], r.to_vec()))?.into_dyn(),
                "attention_mask" => Tensor::from_array(([1, n], vec![1i64; n]))?.into_dyn(),
                "token_type_ids" => Tensor::from_array(([1, n], vec![0i64; n]))?.into_dyn(),
                _ => Tensor::from_array(([0usize, 512], Vec::<f32>::new()))?.into_dyn(),
            };
            inputs.push((k.clone(), v.into()));
        }
        let o = match &mut session {
            Loaded::Mapped(s) => s.run(inputs)?,
            Loaded::File(s) => s.run(inputs)?,
        };
        let (shape, data) = o[o.len() - 1].try_extract_tensor::<f32>()?;
        let dim = shape[shape.len() - 1] as usize;
        // Mean over the tokens (e5); a graph that pools itself has one row.
        let count = data.len() / dim;
        let mut v = vec![0f32; dim];
        for row in data.chunks_exact(dim) {
            for (s, x) in v.iter_mut().zip(row) {
                *s += x / count as f32;
            }
        }
        if keep {
            for x in v {
                out.write_all(&x.to_le_bytes())?;
            }
        }
        Ok(())
    };
    embed(&rows[0], false)?; // the first run also prepares the device
    let (loaded, _, c0) = usage();
    let t0 = Instant::now();
    for r in &rows {
        embed(r, true)?;
    }
    let k = rows.len() as f64;
    let wall = t0.elapsed().as_secs_f64();
    let (now, peak, c1) = usage();
    println!(
        "{} {} threads: wall {:.0} ms, cpu {:.0} ms per text; private {loaded} MB loaded, {now} MB after, {peak} MB peak",
        a[1], threads, wall * 1e3 / k, (c1 - c0) * 1e3 / k
    );
    Ok(())
}
