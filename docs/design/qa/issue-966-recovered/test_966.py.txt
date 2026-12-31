"""Read-only QA on a disposable copy. Run from BeamCraft root on Linux."""
import json, math, shutil, subprocess, tempfile, unittest
from pathlib import Path
from PIL import Image

QA = Path(__file__).resolve().parent
def uid(n):
    return '019a7bf0-0000-7000-8000-000000946'+str(n)

class Native966(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.store = shutil.copytree(QA/'baseline/work', self.root/'work')

    def read(self, cmd):
        return json.loads(subprocess.check_output(['target/debug/beamcraft',cmd,'--store',self.store]))

    def test_geometry(self):
        data = self.read('inspect-elements')
        col,beam = sorted(data['members'], key=lambda m:m['element_id'])
        plate, = data['plates']
        self.assertEqual([x['element_id'] for x in (col,beam,plate)],list(map(uid,[101,102,103])))
        self.assertEqual(col['axis_points_mm'],[[0,0,0],[0,0,1000]])
        self.assertEqual(beam['axis_points_mm'],[[0,162,500],[0,1000,500]])
        self.assertEqual(plate['placement']['translation_mm'],[-90,162,350])
        self.assertEqual(plate['dimensions_mm'],dict(length=300,width=180,thickness=12))
        self.assertEqual(beam['hole_records'],[])
        for part in col,plate:
            self.assertEqual([h['generated_by'] for h in part['hole_records']],[uid(105)]*4)
        for points,(x,y) in zip(plate['holes_mm'],[(25,40),(25,260),(155,40),(155,260)],strict=True):
            self.assertGreaterEqual(len(points),3)
            for p in points:
                self.assertAlmostEqual(math.dist(p,(x,y)),6.75,places=5)
        weld, = self.read('welds')['welds']
        self.assertEqual([weld[k] for k in ('id','main','secondary','length_mm')],[uid(104),uid(102),uid(103),'744'])
        group, = self.read('bolts')['bolt_groups']
        self.assertEqual((group['id'],group['parts']),(uid(105),[uid(101),uid(103)]))
        assembly, = self.read('assemblies')['assemblies']
        self.assertEqual(assembly['parts'],[uid(102),uid(103)])
        self.assertEqual(self.read('check-model')['status'],'green')

    def test_native_open_without_write(self):
        head = self.read('open-revision')['manifest_digest']
        shot = self.root/'open.png'
        response = subprocess.check_output(['xvfb-run','-a','-s','-screen 0 1280x1024x24','target/debug/beamcraft-ui','--workspace',self.store,'--config-dir',self.root/'config','--window-shot',shot],timeout=100)
        self.assertEqual(json.loads(response)['outcome'],'screenshot_saved')
        self.assertEqual(head,self.read('open-revision')['manifest_digest'])
        with Image.open(shot) as im:
            # Reject the empty viewport on the pinned Linux dark theme.
            pixels=im.convert('RGB').crop((330,235,890,785))
            self.assertGreater(sum(1 for r,g,b in getattr(pixels, "get_flattened_data", pixels.getdata)() if 55<r<155 and r<g<b and b-r<45),5000)
        shutil.copyfile(shot,QA/'native-master.png')

if __name__ == '__main__':
    unittest.main(verbosity=2)
