"""Source/docs parity gate; does not replace host/native/visual acceptance."""
import importlib.util
import json
from pathlib import Path
import re
import unittest
ROOT=Path(__file__).resolve().parent
WORKSPACE=ROOT.parents[1]
class Contracts(unittest.TestCase):
    def test_schema_is_reproducible_and_method_names_match_host(self):
        spec=importlib.util.spec_from_file_location('builder',ROOT/'build_schemas.py');module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
        schemas=module.generate()
        for name,schema in schemas.items():self.assertEqual(json.loads((ROOT/name).read_text(encoding='utf-8')),schema)
        source=(WORKSPACE/'rust/crates/nxtools-extensions/src/api.rs').read_text(encoding='utf-8')
        names=set(re.findall(r'\("([a-z_]+\.[a-z_]+)",',source))
        definitions=schemas['methods.schema.json']['$defs']
        self.assertEqual(names,{name for name in definitions if '.' in name})
        def walk(value,root):
            if isinstance(value,dict):
                if '$ref' in value:
                    self.assertTrue(value['$ref'].startswith('#/$defs/'));self.assertIn(value['$ref'].split('/')[-1],root['$defs'])
                for item in value.values():walk(item,root)
            elif isinstance(value,list):
                for item in value:walk(item,root)
        for schema in schemas.values():walk(schema,schema)
    def test_workflow_structure_covers_only_released_steps_and_bindings(self):
        manifest=json.loads((ROOT/'manifest.schema.json').read_text(encoding='utf-8'))
        definitions=manifest['$defs']
        workflow=definitions['workflow']
        self.assertEqual(workflow['properties']['version'],{'const':1})
        self.assertEqual(workflow['properties']['steps']['maxItems'],64)
        step=definitions['workflowStep']
        self.assertEqual(set(step['required']),{'id','name','comment','action'})
        self.assertEqual(step['properties']['enabled']['default'],True)
        self.assertEqual(step['properties']['post_delay_ms']['default'],0)
        actions=definitions['workflowAction']['oneOf']
        kinds=set()
        for action in actions:
            self.assertFalse(action['additionalProperties'])
            kind=action['properties']['kind']
            kinds.update(kind.get('enum',[kind.get('const')]))
        source=(WORKSPACE/'rust/crates/nxtools-extensions/src/workflow.rs').read_text(encoding='utf-8')
        released=set(re.findall(r'Self::\w+ => "([a-z_]+)"',source))
        self.assertEqual(kinds,released)
        bindings=definitions['workflowText']['oneOf']
        self.assertEqual({binding['properties']['source']['const'] for binding in bindings},{'input','literal','step','variable','context','step_output'})
        for binding in bindings:self.assertFalse(binding['additionalProperties'])
        methods=json.loads((ROOT/'methods.schema.json').read_text(encoding='utf-8'))
        self.assertNotIn('workflow.notify',methods['$defs'])
        self.assertNotIn('workflow.read_text',methods['$defs'])
        self.assertEqual(workflow['properties']['variables']['maxItems'],64)
        self.assertEqual(workflow['properties']['variables']['default'],[])
        self.assertEqual(step['properties']['outputs']['default'],[])
        self.assertEqual({value['properties']['type']['const'] for value in definitions['workflowValue']['oneOf']},{'text','boolean','number','text_list'})
        self.assertEqual(set(definitions['workflowOutput']['required']),{'output','variable_id'})
    def test_workflow_role_results_and_failure_policy_are_explicit(self):
        definitions=json.loads((ROOT/'manifest.schema.json').read_text(encoding='utf-8'))['$defs']
        self.assertEqual(definitions['workflowStep']['properties']['failure_policy']['default'],'stop')
        self.assertEqual(set(definitions['workflowStep']['properties']['failure_policy']['enum']),{'stop','continue'})
        self.assertIn('result',definitions['workflow']['properties'])
        self.assertEqual({item['properties']['kind']['const'] for item in definitions['workflowResult']['oneOf']},{'action','not_handled','resolve','candidates'})
        self.assertEqual({item['properties']['source']['const'] for item in definitions['workflowValueBinding']['oneOf']},{'literal','context','step_output','variable'})
        self.assertEqual(len(definitions['workflowContextField']['enum']),25)
        self.assertEqual(set(definitions['workflowCandidateAction']['oneOf'][0]['properties']),{'type','target'})

    def test_network_origin_declaration_structure_matches_runtime_limits(self):
        manifest=json.loads((ROOT/'manifest.schema.json').read_text(encoding='utf-8'))
        network=manifest['properties']['network']
        self.assertEqual(network['type'],'object')
        self.assertFalse(network['additionalProperties'])
        self.assertEqual(network['required'],[])
        origins=network['properties']['origins']
        self.assertEqual(origins['type'],'array')
        self.assertEqual(origins['maxItems'],32)
        self.assertTrue(origins['uniqueItems'])
        self.assertEqual(origins['items']['type'],'string')
        self.assertEqual(origins['items']['minLength'],1)
        self.assertEqual(origins['items']['maxLength'],8192)
        source=(WORKSPACE/'rust/crates/nxtools-extensions/src/network_declaration.rs').read_text(encoding='utf-8')
        self.assertIn('MAX_NETWORK_ORIGINS: usize = 32;',source)
        self.assertIn('MAX_ORIGIN_BYTES: usize = 8192;',source)
        methods=json.loads((ROOT/'methods.schema.json').read_text(encoding='utf-8'))
        self.assertNotIn('http.request',methods['$defs'],'declarations alone do not enable HTTP')
    def test_examples_declare_only_supported_input_and_listed_files(self):
        for name in ['clipboard-text-tools','download-link-list','github-public-proxy','workflow-starters']:
            package=ROOT/'examples'/name;manifest=json.loads((package/'extension.json').read_text(encoding='utf-8'))
            for path in manifest['files']:self.assertTrue((package/path).is_file())
            for handler in manifest['handlers']:
                accepted=handler.get('accepts')
                if accepted:
                    self.assertTrue(1<=accepted.get('min_items',1)<=accepted.get('max_items',32)<=32)
                    self.assertTrue(set(accepted['kinds'])<={'text','files','image','download'})
if __name__=='__main__':unittest.main()
