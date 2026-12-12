use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, anyhow};
use windows::Win32::Foundation::VARIANT_BOOL;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::Variant::*;
use windows::Win32::System::Wmi::*;
use windows::core::{BSTR, HSTRING, IUnknown, Interface, PCWSTR};

pub fn com_init_mta() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

pub fn com_init_security() {
    unsafe {
        let _ = CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_DEFAULT,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
            None,
        );
    }
}

pub struct Var(pub VARIANT);

impl Drop for Var {
    fn drop(&mut self) {
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

impl Var {
    pub fn empty() -> Var {
        Var(VARIANT::default())
    }

    fn vt(&self) -> u16 {
        unsafe { self.0.Anonymous.Anonymous.vt.0 }
    }

    pub fn i32(v: i32) -> Var {
        let mut x = VARIANT::default();
        unsafe {
            let inner = &mut *x.Anonymous.Anonymous;
            inner.vt = VT_I4;
            inner.Anonymous.lVal = v;
        }
        Var(x)
    }

    pub fn str(s: &str) -> Var {
        let mut x = VARIANT::default();
        unsafe {
            let inner = &mut *x.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from(s));
        }
        Var(x)
    }

    pub fn bytes(b: &[u8]) -> Result<Var> {
        unsafe {
            let psa = SafeArrayCreateVector(VT_UI1, 0, b.len() as u32);
            if psa.is_null() {
                return Err(anyhow!("SafeArrayCreateVector failed"));
            }
            if !b.is_empty() {
                let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
                SafeArrayAccessData(psa, &mut p)?;
                std::ptr::copy_nonoverlapping(b.as_ptr(), p as *mut u8, b.len());
                SafeArrayUnaccessData(psa)?;
            }
            let mut x = VARIANT::default();
            let inner = &mut *x.Anonymous.Anonymous;
            inner.vt = VARENUM(VT_ARRAY.0 | VT_UI1.0);
            inner.Anonymous.parray = psa;
            Ok(Var(x))
        }
    }

    pub fn object(o: &IWbemClassObject) -> Result<Var> {
        let unk: IUnknown = o.cast()?;
        let mut x = VARIANT::default();
        unsafe {
            let inner = &mut *x.Anonymous.Anonymous;
            inner.vt = VT_UNKNOWN;
            inner.Anonymous.punkVal = ManuallyDrop::new(Some(unk));
        }
        Ok(Var(x))
    }

    pub fn to_val(&self) -> Val {
        let vt = self.vt();
        let base = vt & 0x0FFF;
        let is_array = vt & VT_ARRAY.0 != 0;
        unsafe {
            let a = &self.0.Anonymous.Anonymous.Anonymous;
            if is_array {
                let psa = a.parray;
                if psa.is_null() {
                    return Val::Null;
                }
                return read_array(psa, base);
            }
            match VARENUM(base) {
                VT_EMPTY | VT_NULL => Val::Null,
                VT_BOOL => Val::Bool(a.boolVal != VARIANT_BOOL(0)),
                VT_I1 => Val::Int(a.cVal as i64),
                VT_UI1 => Val::Int(a.bVal as i64),
                VT_I2 => Val::Int(a.iVal as i64),
                VT_UI2 => Val::Int(a.uiVal as i64),
                VT_I4 | VT_INT => Val::Int(a.lVal as i64),
                VT_UI4 | VT_UINT => Val::Int(a.ulVal as i64),
                VT_I8 => Val::Int(a.llVal),
                VT_UI8 => Val::Int(a.ullVal as i64),
                VT_R4 => Val::Float(a.fltVal as f64),
                VT_R8 => Val::Float(a.dblVal),
                VT_BSTR => Val::Str(a.bstrVal.to_string()),
                VT_UNKNOWN | VT_DISPATCH => {
                    let unk: Option<IUnknown> = if VARENUM(base) == VT_UNKNOWN {
                        (*a.punkVal).clone()
                    } else {
                        (*a.pdispVal)
                            .as_ref()
                            .and_then(|d| d.cast::<IUnknown>().ok())
                    };
                    match unk.and_then(|u| u.cast::<IWbemClassObject>().ok()) {
                        Some(o) => Val::Obj(Obj(o)),
                        None => Val::Null,
                    }
                }
                _ => Val::Null,
            }
        }
    }
}

unsafe fn read_array(psa: *mut SAFEARRAY, base: u16) -> Val {
    unsafe {
        let lo = SafeArrayGetLBound(psa, 1).unwrap_or(0);
        let hi = SafeArrayGetUBound(psa, 1).unwrap_or(-1);
        let n = if hi >= lo { (hi - lo + 1) as usize } else { 0 };
        let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
        if n == 0 || SafeArrayAccessData(psa, &mut p).is_err() || p.is_null() {
            return match VARENUM(base) {
                VT_BSTR => Val::Strs(vec![]),
                _ => Val::Bytes(vec![]),
            };
        }
        let v = match VARENUM(base) {
            VT_UI1 | VT_I1 => Val::Bytes(std::slice::from_raw_parts(p as *const u8, n).to_vec()),
            VT_BSTR => {
                let items = std::slice::from_raw_parts(p as *const BSTR, n);
                Val::Strs(items.iter().map(|b| b.to_string()).collect())
            }
            VT_I2 => Val::Ints(
                std::slice::from_raw_parts(p as *const i16, n)
                    .iter()
                    .map(|&x| x as i64)
                    .collect(),
            ),
            VT_UI2 => Val::Ints(
                std::slice::from_raw_parts(p as *const u16, n)
                    .iter()
                    .map(|&x| x as i64)
                    .collect(),
            ),
            VT_I4 | VT_INT => Val::Ints(
                std::slice::from_raw_parts(p as *const i32, n)
                    .iter()
                    .map(|&x| x as i64)
                    .collect(),
            ),
            VT_UI4 | VT_UINT => Val::Ints(
                std::slice::from_raw_parts(p as *const u32, n)
                    .iter()
                    .map(|&x| x as i64)
                    .collect(),
            ),
            _ => Val::Null,
        };
        let _ = SafeArrayUnaccessData(psa);
        v
    }
}

#[derive(Clone)]
pub enum Val {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    Ints(Vec<i64>),
    Strs(Vec<String>),
    Obj(Obj),
}

impl Val {
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Val::Int(i) => Some(*i),
            Val::Bool(b) => Some(*b as i64),
            Val::Float(f) => Some(*f as i64),
            Val::Str(s) => s
                .trim()
                .parse::<i64>()
                .ok()
                .or_else(|| s.trim().parse::<f64>().ok().map(|f| f as i64)),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Val::Int(i) => Some(*i as f64),
            Val::Float(f) => Some(*f),
            Val::Str(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Val::Bool(b) => Some(*b),
            Val::Int(i) => Some(*i != 0),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<String> {
        match self {
            Val::Str(s) => Some(s.clone()),
            Val::Int(i) => Some(i.to_string()),
            Val::Float(f) => Some(f.to_string()),
            Val::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Vec<u8> {
        match self {
            Val::Bytes(b) => b.clone(),
            Val::Ints(v) => v.iter().map(|&x| x as u8).collect(),
            _ => vec![],
        }
    }

    pub fn as_strs(&self) -> Vec<String> {
        match self {
            Val::Strs(v) => v.clone(),
            Val::Str(s) => vec![s.clone()],
            _ => vec![],
        }
    }
}

#[derive(Clone)]
pub struct Obj(pub IWbemClassObject);

impl Obj {
    pub fn get(&self, name: &str) -> Val {
        let mut v = Var::empty();
        let h = HSTRING::from(name);
        unsafe {
            if self
                .0
                .Get(PCWSTR(h.as_ptr()), 0, &mut v.0, None, None)
                .is_err()
            {
                return Val::Null;
            }
        }
        v.to_val()
    }

    pub fn put(&self, name: &str, v: &Var) -> Result<()> {
        let h = HSTRING::from(name);
        unsafe {
            self.0
                .Put(PCWSTR(h.as_ptr()), 0, &v.0, 0)
                .with_context(|| format!("cannot set {name}"))
        }
    }

    pub fn text(&self) -> String {
        unsafe {
            self.0
                .GetObjectText(0)
                .map(|b| b.to_string())
                .unwrap_or_default()
        }
    }
}

pub struct Wmi {
    svc: IWbemServices,
}

impl Wmi {
    pub fn connect(namespace: &str) -> Result<Wmi> {
        unsafe {
            let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)
                .context("cannot create the WMI locator")?;
            let svc = loc
                .ConnectServer(
                    &BSTR::from(namespace),
                    &BSTR::new(),
                    &BSTR::new(),
                    &BSTR::new(),
                    0,
                    &BSTR::new(),
                    None,
                )
                .with_context(|| format!("cannot connect to WMI namespace {namespace}"))?;
            let _ = CoSetProxyBlanket(
                &svc,
                10,
                0,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            );
            Ok(Wmi { svc })
        }
    }

    pub fn query(&self, wql: &str) -> Result<Vec<Obj>> {
        unsafe {
            let e = self.svc.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(wql),
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0),
                None,
            )?;
            drain(&e)
        }
    }

    pub fn class(&self, name: &str) -> Result<Obj> {
        unsafe {
            let mut o: Option<IWbemClassObject> = None;
            self.svc
                .GetObject(
                    &BSTR::from(name),
                    WBEM_GENERIC_FLAG_TYPE(0),
                    None,
                    Some(&mut o),
                    None,
                )
                .with_context(|| format!("WMI class {name} not found"))?;
            o.map(Obj)
                .ok_or_else(|| anyhow!("WMI class {name} not found"))
        }
    }

    pub fn instances(&self, class: &str) -> Result<Vec<Obj>> {
        unsafe {
            let e = self.svc.CreateInstanceEnum(
                &BSTR::from(class),
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0),
                None,
            )?;
            drain(&e)
        }
    }

    pub fn method_params(&self, class: &str, method: &str) -> Result<Obj> {
        let cls = self.class(class)?;
        let h = HSTRING::from(method);
        unsafe {
            let mut inp: Option<IWbemClassObject> = None;
            let mut out: Option<IWbemClassObject> = None;
            cls.0
                .GetMethod(PCWSTR(h.as_ptr()), 0, &mut inp, &mut out)
                .with_context(|| format!("method {class}.{method} not found"))?;
            let def =
                inp.ok_or_else(|| anyhow!("method {class}.{method} has no input parameters"))?;
            Ok(Obj(def.SpawnInstance(0)?))
        }
    }

    pub fn spawn(&self, class: &str) -> Result<Obj> {
        let cls = self.class(class)?;
        unsafe { Ok(Obj(cls.0.SpawnInstance(0)?)) }
    }

    pub fn exec(&self, path: &str, method: &str, input: &Obj) -> windows::core::Result<Obj> {
        unsafe {
            let mut out: Option<IWbemClassObject> = None;
            self.svc.ExecMethod(
                &BSTR::from(path),
                &BSTR::from(method),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &input.0,
                Some(&mut out),
                None,
            )?;
            out.map(Obj).ok_or_else(|| {
                windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32))
            })
        }
    }

    pub fn watch_events(
        &self,
        wql: &str,
        stop: &Arc<AtomicBool>,
        mut on_event: impl FnMut(&Obj),
    ) -> Result<()> {
        unsafe {
            let e = self.svc.ExecNotificationQuery(
                &BSTR::from("WQL"),
                &BSTR::from(wql),
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0),
                None,
            )?;
            while !stop.load(Ordering::SeqCst) {
                let mut items: [Option<IWbemClassObject>; 1] = [None];
                let mut n: u32 = 0;
                let hr = e.Next(500, &mut items, &mut n);
                if hr.is_err() {
                    return Err(windows::core::Error::from_hresult(hr).into());
                }
                if n == 1 {
                    if let Some(o) = items[0].take() {
                        on_event(&Obj(o));
                    }
                }
            }
            Ok(())
        }
    }
}

unsafe fn drain(e: &IEnumWbemClassObject) -> Result<Vec<Obj>> {
    unsafe {
        let mut out = Vec::new();
        loop {
            let mut items: [Option<IWbemClassObject>; 1] = [None];
            let mut n: u32 = 0;
            let hr = e.Next(WBEM_INFINITE, &mut items, &mut n);
            if n == 0 {
                if hr.is_err() {
                    return Err(windows::core::Error::from_hresult(hr).into());
                }
                break;
            }
            if let Some(o) = items[0].take() {
                out.push(Obj(o));
            }
        }
        Ok(out)
    }
}

pub fn hresult_of(e: &anyhow::Error) -> Option<i32> {
    e.chain()
        .find_map(|c| c.downcast_ref::<windows::core::Error>())
        .map(|w| w.code().0)
}
