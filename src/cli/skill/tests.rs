use crate::chassis;

#[test]
fn skill_contract_validates() {
    chassis().verify_skill().unwrap();
}
