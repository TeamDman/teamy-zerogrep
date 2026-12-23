pub(super) struct CommitRecord {
    pub hash: String,
    pub time: i64,
    pub date: String,
    pub subject: String,
    pub body: String,
    pub stat: Vec<String>,
}
