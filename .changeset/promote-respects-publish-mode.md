---
"forkctl": patch
---

Honor the manifest's `downstream.publish` mode during `publish --promote` so `append` repositories promote proposals via a fast-forward append bridge instead of force-pushing.
