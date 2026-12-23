#!/usr/bin/env python3
import hashlib, importlib.util, json, pathlib, tempfile, unittest, warnings, zipfile
from argparse import Namespace
ROOT=pathlib.Path(__file__).resolve().parents[1]
spec=importlib.util.spec_from_file_location("plan",ROOT/"scripts/android-update-plan.py")
plan=importlib.util.module_from_spec(spec); spec.loader.exec_module(plan)

class PlanTests(unittest.TestCase):
    def setUp(self):
        self.work=tempfile.TemporaryDirectory()
        self.d=pathlib.Path(self.work.name)
        self.o=self.archive("old.zip","v0.30.1",3001,b"old")
        self.n=self.archive("new.zip","v0.30.4",3004,b"new",{"system.prop":"test=value"})
        self.live={n:hashlib.sha256(b"old"+n.encode()).hexdigest() for n in plan.TOOLS}
        self.j=self.d/"runtime.json"
    def tearDown(self):
        self.work.cleanup()
    def archive(self,name,version,code,seed,extras=None):
        p=self.d/name
        with zipfile.ZipFile(p,"w") as z:
            z.writestr("module.prop",f"id=ssmcp\nversion={version}\nversionCode={code}\n")
            for n in ("customize.sh","service.sh","control.sh"):z.writestr(n,b"never execute this")
            for n in plan.TOOLS:z.writestr("bin/"+n,seed+n.encode())
            for n,b in (extras or {}).items():z.writestr(n,b)
        return p
    def args(self):
        self.j.write_text(json.dumps(self.live))
        return Namespace(rollback_zip=self.o,rollback_sha256=plan.digest(self.o),
                         candidate_zip=self.n,candidate_sha256=plan.digest(self.n),runtime_json=self.j)
    def test_exact_and_boot_only(self):
        r=plan.run(self.args())
        self.assertTrue(r["rollback_exact_runtime"])
        self.assertFalse(r["activation_supported"])
        self.assertEqual(r["candidate"]["boot_payloads"],["system.prop"])
    def test_custom_runtime_not_rollback(self):
        self.live["jq"]="1"*64
        r=plan.run(self.args())
        self.assertFalse(r["rollback_exact_runtime"])
        self.assertEqual(r["rollback_artifact_missing_custom_bytes"],["jq"])
    def test_wrong_running_core(self):
        self.live["ssmcp"]="1"*64
        with self.assertRaisesRegex(ValueError,"runtime core"):plan.run(self.args())
    def test_bad_digest(self):
        a=self.args();a.candidate_sha256="0"*64
        with self.assertRaisesRegex(ValueError,"SHA-256 mismatch"):plan.run(a)
    def test_unsafe_archive_path(self):
        self.n=self.archive("bad.zip","v0.30.4",3004,b"new",{"../escape":b"x"})
        with self.assertRaisesRegex(ValueError,"unsafe ZIP path"):plan.run(self.args())
    def test_symlink(self):
        with zipfile.ZipFile(self.n,"a") as z:
            i=zipfile.ZipInfo("link");i.create_system=3;i.external_attr=0o120777<<16
            z.writestr(i,"elsewhere")
        with self.assertRaisesRegex(ValueError,"non-regular"):plan.run(self.args())
    def test_no_manager_bundle(self):
        self.n=self.archive("bundle.zip","v0.30.4",3004,b"new",{"ssmcp-android.apk":b"x"})
        with self.assertRaisesRegex(ValueError,"manager APK"):plan.run(self.args())
    def test_stale_candidate(self):
        self.n=self.o
        with self.assertRaisesRegex(ValueError,"newer"):plan.run(self.args())
    def test_bad_version_code(self):
        self.n=self.archive("bad-version.zip","v0.30.4",3005,b"new")
        with self.assertRaisesRegex(ValueError,"versionCode"):plan.run(self.args())
    def test_duplicate_entry(self):
        with warnings.catch_warnings():
            warnings.simplefilter("ignore",UserWarning)
            with zipfile.ZipFile(self.n,"a") as z:z.writestr("bin/jq",b"duplicate")
        with self.assertRaisesRegex(ValueError,"duplicate"):plan.run(self.args())
    def test_corrupt_crc(self):
        b=self.n.read_bytes();s=b"newbusybox"
        self.assertIn(s,b)
        self.n.write_bytes(b.replace(s,b"badbusybox",1))
        with self.assertRaisesRegex(ValueError,"CRC"):plan.run(self.args())
    def test_hot_hook_is_not_activation(self):
        with zipfile.ZipFile(self.n,"r") as z:data={n:z.read(n) for n in z.namelist()}
        data["customize.sh"]=b"export MODULE_HOT_INSTALL_REQUEST=true\nexport MODULE_HOT_RUN_SCRIPT=hotinstall.sh"
        with zipfile.ZipFile(self.n,"w") as z:
            for n,x in data.items():z.writestr(n,x)
        r=plan.run(self.args())
        self.assertTrue(r["candidate"]["hot_install_opt_in_mentioned"])
        self.assertFalse(r["activation_supported"])
    def test_missing_runtime(self):
        del self.live["rg"]
        with self.assertRaisesRegex(ValueError,"exactly five"):plan.run(self.args())

if __name__=="__main__":unittest.main()
