# Changelog

## [0.1.0-alpha.23](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.22...v0.1.0-alpha.23) (2027-01-01)


### Bug Fixes

* bind a workflow run to the graph it started with ([#988](https://github.com/koreograf/koreograf/issues/988)) ([610a1b3](https://github.com/koreograf/koreograf/commit/610a1b3d6429cf92f50ca91b64a040498bf98618))
* block new starts during a backup restore ([#991](https://github.com/koreograf/koreograf/issues/991)) ([f233592](https://github.com/koreograf/koreograf/commit/f2335923c65a66ff54c5ebed9ea73d1f8b88abc9))
* cancel node jobs when a workflow is deleted ([#990](https://github.com/koreograf/koreograf/issues/990)) ([610435f](https://github.com/koreograf/koreograf/commit/610435f4042624bfa8fb46858784dfaad03619db))
* do not start a paused schedule from a stale snapshot ([#986](https://github.com/koreograf/koreograf/issues/986)) ([784312a](https://github.com/koreograf/koreograf/commit/784312a308be4318ce77f796a0884a3d59b6016b))
* lock the project checkout during sync and copy ([#984](https://github.com/koreograf/koreograf/issues/984)) ([edfbcaa](https://github.com/koreograf/koreograf/commit/edfbcaa9bd588bdd60158eb09c76a0afca628f66))
* redact stored credential secrets in assistant requests ([#989](https://github.com/koreograf/koreograf/issues/989)) ([edf0378](https://github.com/koreograf/koreograf/commit/edf0378b4ee05ab338046ba9f112a1d1651279b1))
* refuse postgresql migration while jobs or runs wait ([#987](https://github.com/koreograf/koreograf/issues/987)) ([ecadb29](https://github.com/koreograf/koreograf/commit/ecadb293e7a0b4005ef7cffe6654884c45433e6c))
* refuse startup when an existing secret.key is invalid ([#985](https://github.com/koreograf/koreograf/issues/985)) ([81a66c0](https://github.com/koreograf/koreograf/commit/81a66c056158cca740a0c907739981fccc3d6fb1))
* revalidate ldap api tokens against the directory ([#983](https://github.com/koreograf/koreograf/issues/983)) ([97a7537](https://github.com/koreograf/koreograf/commit/97a7537e3838370707eb72b9b7dcc9b2d143aaa6))
* roll back restore when the secret key swap fails ([#982](https://github.com/koreograf/koreograf/issues/982)) ([fe14c4e](https://github.com/koreograf/koreograf/commit/fe14c4e08194c0d08da344c8f88e2ef00d2b71ee))

## [0.1.0-alpha.22](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.21...v0.1.0-alpha.22) (2026-12-17)


### Features

* add a dependency cache admin page ([#969](https://github.com/koreograf/koreograf/issues/969)) ([3412203](https://github.com/koreograf/koreograf/commit/3412203f46c1ea7164e3d2ca4ec9ba19aa797553))
* store cache sets per requirements ([#967](https://github.com/koreograf/koreograf/issues/967)) ([333d976](https://github.com/koreograf/koreograf/commit/333d976249bf5d82743de583105aebf26f51dfce))


### Bug Fixes

* refresh moving galaxy roles ([#963](https://github.com/koreograf/koreograf/issues/963)) ([83e41c0](https://github.com/koreograf/koreograf/commit/83e41c0a22da7c6a1fc447649de5f44150d46bfa))

## [0.1.0-alpha.21](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.20...v0.1.0-alpha.21) (2026-12-14)


### Features

* send email when a job or workflow ends ([#959](https://github.com/koreograf/koreograf/issues/959)) ([e1a631a](https://github.com/koreograf/koreograf/commit/e1a631a0da15d057f8c3116b7f13f9f770f5e89c))


### Bug Fixes

* align the constructed form rows ([#916](https://github.com/koreograf/koreograf/issues/916)) ([adf5031](https://github.com/koreograf/koreograf/commit/adf50319e9b403d33fd0637ecc71628156ea1c0e))
* bound the inventory group depth walk ([#927](https://github.com/koreograf/koreograf/issues/927)) ([4606e0d](https://github.com/koreograf/koreograf/commit/4606e0d11957cf36e1395f52f5d5962504de0537))
* cache parsed inventories ([#947](https://github.com/koreograf/koreograf/issues/947)) ([2bb0cb1](https://github.com/koreograf/koreograf/commit/2bb0cb157b9b9b1ad61019abdebd499da5b27c36))
* hash session tokens and raise the pbkdf2 factor ([#926](https://github.com/koreograf/koreograf/issues/926)) ([b938e56](https://github.com/koreograf/koreograf/commit/b938e560d58d96fbaad925c874b0bf8d99953c46))
* keep constructed evaluation off the async workers ([#935](https://github.com/koreograf/koreograf/issues/935)) ([81626ce](https://github.com/koreograf/koreograf/commit/81626ce9bac4e2ae3a251d256a1d6852a03feaf9))
* keep image collections on the ansible path ([#956](https://github.com/koreograf/koreograf/issues/956)) ([4e20d3e](https://github.com/koreograf/koreograf/commit/4e20d3e4f9f07aa35b9aaa68c27a1e760492490f))
* keep probes out of the overview request ([#948](https://github.com/koreograf/koreograf/issues/948)) ([844c047](https://github.com/koreograf/koreograf/commit/844c0478eca96f82d4985434b01f530be7643c69))
* keep sqlite writes off the async workers ([#944](https://github.com/koreograf/koreograf/issues/944)) ([29de197](https://github.com/koreograf/koreograf/commit/29de197eaf03cc9b15c95a374b6d397683269381))
* keep the job list search fast ([#946](https://github.com/koreograf/koreograf/issues/946)) ([de49952](https://github.com/koreograf/koreograf/commit/de49952c4261421d136e353877e1a08fd57ff32c))
* log failed secret and job state writes ([#930](https://github.com/koreograf/koreograf/issues/930)) ([3746ed7](https://github.com/koreograf/koreograf/commit/3746ed772d514f0307da5a566b1369e50c24326a))
* make constructed evaluation linear ([#934](https://github.com/koreograf/koreograf/issues/934)) ([acf2727](https://github.com/koreograf/koreograf/commit/acf27273aac70eb54301c592c52bbccffd372325))
* prune the activity log without a scan ([#945](https://github.com/koreograf/koreograf/issues/945)) ([6204349](https://github.com/koreograf/koreograf/commit/62043495367a5f0521136c862b00294d2626d9d6))
* write each netbox host name once ([#957](https://github.com/koreograf/koreograf/issues/957)) ([91e3fc1](https://github.com/koreograf/koreograf/commit/91e3fc139d1e45c74c37ebe71e4bdc8d952d04af))

## [0.1.0-alpha.20](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.19...v0.1.0-alpha.20) (2026-12-09)


### Features

* add a guided constructed inventory form ([#913](https://github.com/koreograf/koreograf/issues/913)) ([cda0a6b](https://github.com/koreograf/koreograf/commit/cda0a6bfec50227f0a3038407db5643fe6122be1))
* add constructed inventories ([#907](https://github.com/koreograf/koreograf/issues/907)) ([741ebe2](https://github.com/koreograf/koreograf/commit/741ebe2cba341a9d3527b7f26cac79e38b4274f9))
* color ansible and tofu log patterns ([#904](https://github.com/koreograf/koreograf/issues/904)) ([1f74908](https://github.com/koreograf/koreograf/commit/1f74908360469c735999f058005c18e7d6acc423))


### Bug Fixes

* align the inventory host search ([#908](https://github.com/koreograf/koreograf/issues/908)) ([a6007de](https://github.com/koreograf/koreograf/commit/a6007decf0f8a0d74d46413933d694f8808e11cb))
* make long group child lists readable ([#910](https://github.com/koreograf/koreograf/issues/910)) ([24f618f](https://github.com/koreograf/koreograf/commit/24f618f3ef21f4b2d288eaf960ed545fac8cba0d))
* shorten long host group lists ([#909](https://github.com/koreograf/koreograf/issues/909)) ([f1759bc](https://github.com/koreograf/koreograf/commit/f1759bcbb28d8e88ea0485a4ea168c2cbedf1bca))

## [0.1.0-alpha.19](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.18...v0.1.0-alpha.19) (2026-12-07)


### Features

* add an optional ansible fact cache ([#779](https://github.com/koreograf/koreograf/issues/779)) ([15e43f0](https://github.com/koreograf/koreograf/commit/15e43f061c5939087e24970c8a78192df8cc17f4))
* show session devices and end all others ([#808](https://github.com/koreograf/koreograf/issues/808)) ([bc3012c](https://github.com/koreograf/koreograf/commit/bc3012cd5679da49de51b1ff712cf40e9c61c5c0))


### Bug Fixes

* announce sign-in errors as alerts ([#814](https://github.com/koreograf/koreograf/issues/814)) ([de22db7](https://github.com/koreograf/koreograf/commit/de22db7f6eb37e5231aa12e6619874d38a67e4a1))
* ask for the current password on change ([#803](https://github.com/koreograf/koreograf/issues/803)) ([95435fd](https://github.com/koreograf/koreograf/commit/95435fd371b438dca1b4097be240ba1dbd916d9b))
* close the small accessibility gaps ([#802](https://github.com/koreograf/koreograf/issues/802)) ([9beb4e1](https://github.com/koreograf/koreograf/commit/9beb4e10d253e0be7266a70c2c037f13636c7645))
* confirm account actions and clarify errors ([#873](https://github.com/koreograf/koreograf/issues/873)) ([3ab4e8d](https://github.com/koreograf/koreograf/commit/3ab4e8dca2fb819cfafca8a4d64208b9913cf494))
* confirm before a webhook test starts a job ([#857](https://github.com/koreograf/koreograf/issues/857)) ([f48596b](https://github.com/koreograf/koreograf/commit/f48596bae45dd879882f154514c3599530a72e98))
* confirm before canceling a running job ([#810](https://github.com/koreograf/koreograf/issues/810)) ([d2ad197](https://github.com/koreograf/koreograf/commit/d2ad197d05e408981259f3d39941f4d951ff03cd))
* confirm team member removal ([#863](https://github.com/koreograf/koreograf/issues/863)) ([d59ca54](https://github.com/koreograf/koreograf/commit/d59ca548163f7807c935afcef0840afc095ab398))
* correct copy, errors and launch controls ([#845](https://github.com/koreograf/koreograf/issues/845)) ([4fcffba](https://github.com/koreograf/koreograf/commit/4fcffba7899f6bfc8b1588a937fd27a8c1febce4))
* **deps:** update cargo non-major ([#846](https://github.com/koreograf/koreograf/issues/846)) ([45093f5](https://github.com/koreograf/koreograf/commit/45093f570b86b4dee1df8f5047af843115dfc7e9))
* **deps:** update debian:bookworm-slim docker digest to e67eeea ([#771](https://github.com/koreograf/koreograf/issues/771)) ([c0fb6ba](https://github.com/koreograf/koreograf/commit/c0fb6ba29ea494b9d2128b14f867c1c681b49c95))
* **deps:** update execution environment images ([#847](https://github.com/koreograf/koreograf/issues/847)) ([525eaff](https://github.com/koreograf/koreograf/commit/525eaffae279257c398bf4d49f8117357ef13dde))
* **deps:** update rustls-webpki (RUSTSEC-2026-0382) and serde_json (RUSTSEC-2026-0649, RUSTSEC-2026-0650) ([cf6d97d](https://github.com/koreograf/koreograf/commit/cf6d97d2b9c7e118a380bc8806beee1346b3dddd))
* **deps:** update rustls-webpki (RUSTSEC-2026-0382) and serde_json (RUSTSEC-2026-0649, RUSTSEC-2026-0650) ([61b4f3f](https://github.com/koreograf/koreograf/commit/61b4f3fd3a6e932cc88a8b881804aa81365c44ff))
* explain backup restore failures ([#868](https://github.com/koreograf/koreograf/issues/868)) ([1c7b798](https://github.com/koreograf/koreograf/commit/1c7b798a20f3bb1bdb17030f8cc412537971997f))
* focus cancel in danger dialogs ([#818](https://github.com/koreograf/koreograf/issues/818)) ([cf301c2](https://github.com/koreograf/koreograf/commit/cf301c209caef3c31adc2208716d48835f056318))
* focus cancel in the remaining danger dialogs ([#870](https://github.com/koreograf/koreograf/issues/870)) ([b7eb07f](https://github.com/koreograf/koreograf/commit/b7eb07f72cf939888548935e29ec78e143997208))
* guard unsaved settings and stop enter saves ([#862](https://github.com/koreograf/koreograf/issues/862)) ([ebf7f5b](https://github.com/koreograf/koreograf/commit/ebf7f5b141b8b1d8552715ccda49578482901639))
* honor the per-field prompt selection ([#809](https://github.com/koreograf/koreograf/issues/809)) ([1d94ee4](https://github.com/koreograf/koreograf/commit/1d94ee4b508f743058bf51d54e1fb6ba1279a7e8))
* keep focus when reordering groups ([#874](https://github.com/koreograf/koreograf/issues/874)) ([0cea261](https://github.com/koreograf/koreograf/commit/0cea261fd23c270c9e09e63918a4ffc0646fcc5f))
* keep overview status columns visible ([#807](https://github.com/koreograf/koreograf/issues/807)) ([551e020](https://github.com/koreograf/koreograf/commit/551e02020996a940eb76465b4c3a8d17d50f813d))
* keep schedule dialogs read-only for viewers ([#858](https://github.com/koreograf/koreograf/issues/858)) ([986407e](https://github.com/koreograf/koreograf/commit/986407e766447dfed2d56cf48e8dd75b89d09928))
* keep the deep link after sign-in ([#811](https://github.com/koreograf/koreograf/issues/811)) ([0b69f13](https://github.com/koreograf/koreograf/commit/0b69f1342169af998e7a30c58b65d528ee63ad36))
* limit user display names and show password rules ([#856](https://github.com/koreograf/koreograf/issues/856)) ([2d7bbd3](https://github.com/koreograf/koreograf/commit/2d7bbd35dcebafb52ba604456e9106030eb1c2e3))
* link form errors to their fields ([#878](https://github.com/koreograf/koreograf/issues/878)) ([5d36fd6](https://github.com/koreograf/koreograf/commit/5d36fd6387d3c6a271a0f934b4e63e9602461630))
* link netbox virtual machines to their page ([#778](https://github.com/koreograf/koreograf/issues/778)) ([dad2c2e](https://github.com/koreograf/koreograf/commit/dad2c2ec8a663c03b9d16c98b110862a21ed30c8))
* mark required credential fields ([#866](https://github.com/koreograf/koreograf/issues/866)) ([87b91ab](https://github.com/koreograf/koreograf/commit/87b91abb1ac9319298bd8d4a66d22c4d808f3b60))
* mask secret extra vars for viewers ([#801](https://github.com/koreograf/koreograf/issues/801)) ([1813d95](https://github.com/koreograf/koreograf/commit/1813d95f5d11dc91d2a9d4f6df50be8f34c08f02))
* name form controls and restore focus ([#875](https://github.com/koreograf/koreograf/issues/875)) ([5eefefe](https://github.com/koreograf/koreograf/commit/5eefefe5c9aae501c22a73771ac01b613764a9e0))
* paginate the account session list ([#865](https://github.com/koreograf/koreograf/issues/865)) ([8198124](https://github.com/koreograf/koreograf/commit/8198124cfe4502ac60d9a67d15a3d400952eb5fa))
* polish the assistant panel ([#806](https://github.com/koreograf/koreograf/issues/806)) ([9d9fbf2](https://github.com/koreograf/koreograf/commit/9d9fbf27eeaa6d0e94baed7135206f1497c6cf86))
* prevent horizontal scroll at 320px ([#817](https://github.com/koreograf/koreograf/issues/817)) ([8b9c447](https://github.com/koreograf/koreograf/commit/8b9c4475dba1cf18ff77de9d3e4a110c14d16436))
* raise the field border contrast ([#812](https://github.com/koreograf/koreograf/issues/812)) ([159dcde](https://github.com/koreograf/koreograf/commit/159dcde34b49b50886d1118fb76b16f9fd0471ce))
* redact secret extra vars on every viewer response ([#851](https://github.com/koreograf/koreograf/issues/851)) ([89a5087](https://github.com/koreograf/koreograf/commit/89a50878a717add5a644e1582688d203dfffd42f))
* reject ambiguous assistant actions ([#800](https://github.com/koreograf/koreograf/issues/800)) ([6b084eb](https://github.com/koreograf/koreograf/commit/6b084eb6e7392005fae9548a24c3a46004fea09f))
* reject blank template group names ([#871](https://github.com/koreograf/koreograf/issues/871)) ([fe6a664](https://github.com/koreograf/koreograf/commit/fe6a664626d854fad2c8b0097de5fd2b9210b2a6))
* remove the setup password after sign-in ([#867](https://github.com/koreograf/koreograf/issues/867)) ([a113246](https://github.com/koreograf/koreograf/commit/a113246821e20922fd4415f8941207025676becb))
* require a weekday for weekly schedules ([#864](https://github.com/koreograf/koreograf/issues/864)) ([a347abb](https://github.com/koreograf/koreograf/commit/a347abb78b2d208987e31b034a00949ed0928311))
* reveal the settings tab with the error ([#855](https://github.com/koreograf/koreograf/issues/855)) ([cca9a08](https://github.com/koreograf/koreograf/commit/cca9a081b7635b90696e4eb7bfb1e4063a73a17d))
* show assistant action arguments ([#854](https://github.com/koreograf/koreograf/issues/854)) ([f911359](https://github.com/koreograf/koreograf/commit/f911359568f5d62db1796a52119462217412ab13))
* show deliveries for every webhook ([#861](https://github.com/koreograf/koreograf/issues/861)) ([99aee9c](https://github.com/koreograf/koreograf/commit/99aee9ca19645a02e34147f7e88c43c041575b0d))
* simplify the prompt-on-launch dialog ([#813](https://github.com/koreograf/koreograf/issues/813)) ([5b9ce08](https://github.com/koreograf/koreograf/commit/5b9ce087a03b65af6c9da8ff83ead64edc2d1f37))
* stop dialog click-through and name launches ([#844](https://github.com/koreograf/koreograf/issues/844)) ([e42452d](https://github.com/koreograf/koreograf/commit/e42452d6d50563aa5f1213fec74f7df5c14181ac))
* stop double clicks creating two tokens ([#869](https://github.com/koreograf/koreograf/issues/869)) ([8e0913b](https://github.com/koreograf/koreograf/commit/8e0913bf05e5f2cb6c86974a5c733aa9fc947398))
* trap focus in the mobile navigation ([#816](https://github.com/koreograf/koreograf/issues/816)) ([8696bed](https://github.com/koreograf/koreograf/commit/8696bed7a5b8fd7156165e095b98d94d5ca0e748))
* treat the settings reset as destructive ([#819](https://github.com/koreograf/koreograf/issues/819)) ([2765e98](https://github.com/koreograf/koreograf/commit/2765e98ee0af8c4ef2dc0d9bca594c820e5125a0))
* use one host search and status filter ([#815](https://github.com/koreograf/koreograf/issues/815)) ([dbc5ae2](https://github.com/koreograf/koreograf/commit/dbc5ae2371d3fbb30bdd4e3b910c332f729c3416))
* validate environment image references ([#853](https://github.com/koreograf/koreograf/issues/853)) ([abb1428](https://github.com/koreograf/koreograf/commit/abb1428317432365ecf4d27d3ec96d8361d063cd))
* validate the directory user filter ([#852](https://github.com/koreograf/koreograf/issues/852)) ([8fd38e9](https://github.com/koreograf/koreograf/commit/8fd38e95765d335a85850cb900b985bc0744c1f1))
* validate yaml inventory sources ([#872](https://github.com/koreograf/koreograf/issues/872)) ([ce0c523](https://github.com/koreograf/koreograf/commit/ce0c5237bc05f92ac8cb85f8719e69f94bf7b827))

## [0.1.0-alpha.18](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.17...v0.1.0-alpha.18) (2026-11-29)


### Features

* group templates into collapsible groups ([#695](https://github.com/koreograf/koreograf/issues/695)) ([97a9abf](https://github.com/koreograf/koreograf/commit/97a9abf9af025dd659c58d36832c7e63331d3011))


### Bug Fixes

* address template group review notes ([#700](https://github.com/koreograf/koreograf/issues/700)) ([3238b02](https://github.com/koreograf/koreograf/commit/3238b02564bd5bb0407db70504ee19de0bcd0ac5))
* compute the host glance from a latest table ([#746](https://github.com/koreograf/koreograf/issues/746)) ([4a7cb52](https://github.com/koreograf/koreograf/commit/4a7cb52cc1af50fdb5fcb29bc218b8ec0a98a4bc))
* cover every route in the access property tests ([#766](https://github.com/koreograf/koreograf/issues/766)) ([e22b542](https://github.com/koreograf/koreograf/commit/e22b54288fbcfa9aadeabea641ada8cc7475359e))
* default the job host filter to all hosts ([#684](https://github.com/koreograf/koreograf/issues/684)) ([e70e18f](https://github.com/koreograf/koreograf/commit/e70e18f691c8931bb8265184a2df705c99c2c3e6))
* drop the job parameter scan on inventory delete ([#747](https://github.com/koreograf/koreograf/issues/747)) ([a43651f](https://github.com/koreograf/koreograf/commit/a43651f666010c1e116d940613583a31dd005ac2))
* end other sessions when the password changes ([#692](https://github.com/koreograf/koreograf/issues/692)) ([3c72f79](https://github.com/koreograf/koreograf/commit/3c72f791ba6dff8c8bb19e7eb81c29321aeafa7a))
* guard credentials used by workflow node overrides ([#756](https://github.com/koreograf/koreograf/issues/756)) ([fab9520](https://github.com/koreograf/koreograf/commit/fab952095f0490988b739fcf406dedb08a4fd185))
* index job finish times and aggregate in sql ([#748](https://github.com/koreograf/koreograf/issues/748)) ([5477911](https://github.com/koreograf/koreograf/commit/54779111a72506b30a1c1af6a1338d7db6e7c85f))
* keep canceled workflow runs canceled ([#751](https://github.com/koreograf/koreograf/issues/751)) ([acc7c1d](https://github.com/koreograf/koreograf/commit/acc7c1d8eac4fc47e894080adc5cd881ee7917df))
* keep default environments after a settings reset ([#690](https://github.com/koreograf/koreograf/issues/690)) ([6ec504d](https://github.com/koreograf/koreograf/commit/6ec504d7f1dc8a45e04e5fac3eb1d9084357b13b))
* keep one active admin under concurrent demotions ([#750](https://github.com/koreograf/koreograf/issues/750)) ([e5fc874](https://github.com/koreograf/koreograf/commit/e5fc8743bbc452da32044df52608effcb4f6cc33))
* keep one group per template ([#698](https://github.com/koreograf/koreograf/issues/698)) ([80a8f41](https://github.com/koreograf/koreograf/commit/80a8f415abf9611f0820fa4ce15d124316976c62))
* keep workflow runs running while nodes run ([#753](https://github.com/koreograf/koreograf/issues/753)) ([ecad7a6](https://github.com/koreograf/koreograf/commit/ecad7a6c7dbd438f3ff8ee4d53286d7eaa3b336c))
* limit the inventory size ([#686](https://github.com/koreograf/koreograf/issues/686)) ([2421495](https://github.com/koreograf/koreograf/commit/2421495ddebb2b9ccf8a926a7e83e45d03773033))
* make template group saves atomic ([#707](https://github.com/koreograf/koreograf/issues/707)) ([8945fe3](https://github.com/koreograf/koreograf/commit/8945fe33d9b633aa6fb4656c43e7d40f0a726c45))
* quote numeric-looking netbox host names ([#749](https://github.com/koreograf/koreograf/issues/749)) ([b12e65b](https://github.com/koreograf/koreograf/commit/b12e65b92f951d14ada34f5fd624691d15e767ad))
* redirect the environments list to runtime ([#683](https://github.com/koreograf/koreograf/issues/683)) ([1e35db9](https://github.com/koreograf/koreograf/commit/1e35db987324a049bedd97a9ab30bea728cbe30c))
* refuse deleting templates and workflows in use ([#754](https://github.com/koreograf/koreograf/issues/754)) ([e4dba15](https://github.com/koreograf/koreograf/commit/e4dba156d09537543c8a030983de222393dd2f6c))
* refuse tokens for a disabled service account ([#694](https://github.com/koreograf/koreograf/issues/694)) ([ab3d9c0](https://github.com/koreograf/koreograf/commit/ab3d9c0b0e51ba227be5708ffba2f7a489eeb8d3))
* reject names made only of invisible characters ([#745](https://github.com/koreograf/koreograf/issues/745)) ([e799480](https://github.com/koreograf/koreograf/commit/e799480c4fbb4165395d618ee9d79d2d5bafbbc4))
* reject out-of-range template group positions ([#708](https://github.com/koreograf/koreograf/issues/708)) ([bee9e48](https://github.com/koreograf/koreograf/commit/bee9e485d596758e56f42e44d8ee352d8d325b82))
* return 409 when canceling a finished job ([#693](https://github.com/koreograf/koreograf/issues/693)) ([36bb33e](https://github.com/koreograf/koreograf/commit/36bb33e157d5bb36c57dab7f46c995183a784c56))
* run due schedules on postgresql ([#752](https://github.com/koreograf/koreograf/issues/752)) ([db58b16](https://github.com/koreograf/koreograf/commit/db58b16401e590bf2340fd3367528713baf0e7cb))
* stop admins removing their own team membership ([#688](https://github.com/koreograf/koreograf/issues/688)) ([961e8bb](https://github.com/koreograf/koreograf/commit/961e8bbc788055443e39c37e9f8f6d39a1206fbd))
* stop double-counting dashboard day totals ([#685](https://github.com/koreograf/koreograf/issues/685)) ([36f950e](https://github.com/koreograf/koreograf/commit/36f950ede3b370226f0d0f6feeab7490dd136492))
* tidy the template list when filtering ([#716](https://github.com/koreograf/koreograf/issues/716)) ([89b907e](https://github.com/koreograf/koreograf/commit/89b907eeb04b1dd8ec806ba4d8851b9c7e5e48f1))
* wrap long template group names on phones ([#715](https://github.com/koreograf/koreograf/issues/715)) ([519608f](https://github.com/koreograf/koreograf/commit/519608fc43a5a0ed0831222d29814a1e903430f0))

## [0.1.0-alpha.17](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.16...v0.1.0-alpha.17) (2026-11-25)


### Features

* add a primary launch action and recent templates to the overview ([#664](https://github.com/koreograf/koreograf/issues/664)) ([9fd41ab](https://github.com/koreograf/koreograf/commit/9fd41ab5a1769f8d4d09512d993d4c5bf3da83e1))
* add rates and drill-down to the dashboard ([#670](https://github.com/koreograf/koreograf/issues/670)) ([757df94](https://github.com/koreograf/koreograf/commit/757df9467e87f0787cc872b2c58c59c301ce3a28))
* allow relaunching successful jobs ([#660](https://github.com/koreograf/koreograf/issues/660)) ([bd7c378](https://github.com/koreograf/koreograf/commit/bd7c378da9a964c8154af009450f3220d45e3043))
* let templates mark single fields as prompt on launch ([#657](https://github.com/koreograf/koreograf/issues/657)) ([9d03352](https://github.com/koreograf/koreograf/commit/9d033527b66e3b00c75f55efbdc96a16ea185737))
* restructure the overview around kpis and attention items ([#662](https://github.com/koreograf/koreograf/issues/662)) ([0d2ad51](https://github.com/koreograf/koreograf/commit/0d2ad510db2d124ac249a67d60c742cc92329023))


### Bug Fixes

* clarify overview navigation and labels ([#671](https://github.com/koreograf/koreograf/issues/671)) ([d865373](https://github.com/koreograf/koreograf/commit/d86537333294faabe552d06b2abb0fc68b838a3f))
* collapse empty glance cards into a compact healthy state ([#666](https://github.com/koreograf/koreograf/issues/666)) ([aa978c4](https://github.com/koreograf/koreograf/commit/aa978c4575e06223af97d194eb8ff57313a9ad86))
* land users without a team on a lean empty state ([#663](https://github.com/koreograf/koreograf/issues/663)) ([27fe44a](https://github.com/koreograf/koreograf/commit/27fe44a7143681e2d8aa7b1303da4ef36d6af6d5))
* list running jobs before pending ones in the overview queue ([#661](https://github.com/koreograf/koreograf/issues/661)) ([2876751](https://github.com/koreograf/koreograf/commit/2876751937646786e2fa2834a259809d28deb4c1))
* refresh galaxy caches when requirements change ([#669](https://github.com/koreograf/koreograf/issues/669)) ([3942e1e](https://github.com/koreograf/koreograf/commit/3942e1e81561ef280cbd60178a8b04d90e79b130))
* show only onboarding on an empty team overview ([#668](https://github.com/koreograf/koreograf/issues/668)) ([3b03083](https://github.com/koreograf/koreograf/commit/3b030831dd06d26ad5c8f5154da853dec1be89e8))

## [0.1.0-alpha.16](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.15...v0.1.0-alpha.16) (2026-11-24)


### Features

* add service accounts for ci api tokens ([#641](https://github.com/koreograf/koreograf/issues/641)) ([c16291a](https://github.com/koreograf/koreograf/commit/c16291ac1772306db793848feda80aab7285f47c))
* choose plan or apply when launching an opentofu template ([#643](https://github.com/koreograf/koreograf/issues/643)) ([5d0aab7](https://github.com/koreograf/koreograf/commit/5d0aab7ac5e84e1811dbf211e6fd5723621146a1))
* open the assistant as a floating panel with page context ([#646](https://github.com/koreograf/koreograf/issues/646)) ([275dc5f](https://github.com/koreograf/koreograf/commit/275dc5fd4db76116dc913c2a91214f3c69800c27))
* render ansi colors and a compact header on shell output ([#645](https://github.com/koreograf/koreograf/issues/645)) ([dc3d99d](https://github.com/koreograf/koreograf/commit/dc3d99dc00481327b47e438360ca5bde95c87117))
* show queue, schedules and failing hosts on the dashboard ([#642](https://github.com/koreograf/koreograf/issues/642)) ([f487c49](https://github.com/koreograf/koreograf/commit/f487c4978853c0f50c59e87c8a054f9924176263))
* show structured opentofu output with a raw log toggle ([#644](https://github.com/koreograf/koreograf/issues/644)) ([9a92ea6](https://github.com/koreograf/koreograf/commit/9a92ea6cd82c331364c719a165285b82ff457853))


### Bug Fixes

* correct template vault hint and secret remove checkbox layout ([#640](https://github.com/koreograf/koreograf/issues/640)) ([17212b9](https://github.com/koreograf/koreograf/commit/17212b9bb8429ee829cfb058718ee5373722a632))
* hide the page heading focus ring on load ([#629](https://github.com/koreograf/koreograf/issues/629)) ([8cd6477](https://github.com/koreograf/koreograf/commit/8cd64771f5858d7bf2d0187e78a357e0a61535e0))
* let read-only api tokens use mcp read tools ([#639](https://github.com/koreograf/koreograf/issues/639)) ([ecb0917](https://github.com/koreograf/koreograf/commit/ecb09171e09518572b338042663a46e840295997))

## [0.1.0-alpha.15](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.14...v0.1.0-alpha.15) (2026-11-22)


### Bug Fixes

* load group_vars and host_vars next to project inventories ([#620](https://github.com/koreograf/koreograf/issues/620)) ([4108a33](https://github.com/koreograf/koreograf/commit/4108a33103d7ef383fed40910c85d297afe94a24))

## [0.1.0-alpha.14](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.13...v0.1.0-alpha.14) (2026-11-22)


### Features

* add a docker compose example with postgresql ([#565](https://github.com/koreograf/koreograf/issues/565)) ([d59fcba](https://github.com/koreograf/koreograf/commit/d59fcbaf640bdbf3d99fcd7df6db3e0ee302774a))
* add an activity log of who changed what and when ([#568](https://github.com/koreograf/koreograf/issues/568)) ([28d5d7f](https://github.com/koreograf/koreograf/commit/28d5d7f14e54794b722f6357f6dff7287416b7a1))
* add read-only personal API tokens ([#613](https://github.com/koreograf/koreograf/issues/613)) ([106208a](https://github.com/koreograf/koreograf/commit/106208a8924829c54546e7edf12034c35db8b66c))
* bound hook delivery history ([#614](https://github.com/koreograf/koreograf/issues/614)) ([d86af64](https://github.com/koreograf/koreograf/commit/d86af64736dde4155b3a2ba3972185575796864e))
* bound job log and work-directory retention ([#585](https://github.com/koreograf/koreograf/issues/585)) ([3523d4f](https://github.com/koreograf/koreograf/commit/3523d4fd2595757dd7c83b8c3f2aa8623d31efd5))
* bound workflow run history ([#612](https://github.com/koreograf/koreograf/issues/612)) ([f8c1658](https://github.com/koreograf/koreograf/commit/f8c16588fc325f4565d0324c7b4ac1cd7dcc39cc))
* cap concurrent job execution ([#584](https://github.com/koreograf/koreograf/issues/584)) ([cd8b666](https://github.com/koreograf/koreograf/commit/cd8b6664d158060377a56fbbb959a037b4ce28c2))
* cap concurrent jobs per team ([#602](https://github.com/koreograf/koreograf/issues/602)) ([7621fed](https://github.com/koreograf/koreograf/commit/7621fedba70d325a3a4fff3a2270f48aeda6af52))
* clear the dependency cache from the ui ([#580](https://github.com/koreograf/koreograf/issues/580)) ([aad0abe](https://github.com/koreograf/koreograf/commit/aad0abecfe89f81b1e9ec5634ec4d26e6e0e8193))
* expire personal api tokens ([#583](https://github.com/koreograf/koreograf/issues/583)) ([7599a2d](https://github.com/koreograf/koreograf/commit/7599a2de096e408de962008e26173403194032ce))
* list and revoke active sessions ([#601](https://github.com/koreograf/koreograf/issues/601)) ([944401e](https://github.com/koreograf/koreograf/commit/944401ea7e26ba886bdcee4c414b83d2d91a2a39))
* load host task detail past the structured event cap ([#615](https://github.com/koreograf/koreograf/issues/615)) ([2317542](https://github.com/koreograf/koreograf/commit/23175428a21786c2131295a852b2d29343cbb37c))
* make the web ui usable on phones ([#563](https://github.com/koreograf/koreograf/issues/563)) ([265289e](https://github.com/koreograf/koreograf/commit/265289eb2437f735882ed2215cf5bf16c2be585f))
* scale the job host summary to thousands of hosts ([#604](https://github.com/koreograf/koreograf/issues/604)) ([7776569](https://github.com/koreograf/koreograf/commit/7776569f7cf5e4d2d6fc3f8d124ed6b98d71aaa6))
* show structured ansible output with a raw log toggle ([#592](https://github.com/koreograf/koreograf/issues/592)) ([1925f33](https://github.com/koreograf/koreograf/commit/1925f331ba17b8a7e1ab7973e80e209dbd90e592))
* sync inventories and projects from their list views ([#566](https://github.com/koreograf/koreograf/issues/566)) ([ff10dad](https://github.com/koreograf/koreograf/commit/ff10dadec3ea38b832625dee6ae22f6cc528d6ff))


### Bug Fixes

* block private and link-local targets for netbox urls ([#617](https://github.com/koreograf/koreograf/issues/617)) ([7a24830](https://github.com/koreograf/koreograf/commit/7a248307963ead3df325ac7118955030b81ce35b))
* keep the job page cursor from skipping a raw log line ([#599](https://github.com/koreograf/koreograf/issues/599)) ([841e737](https://github.com/koreograf/koreograf/commit/841e7375c9db5735cbcf4a49605f04b63058aa3f))
* keep the launch dialog action bar off the limit field ([#588](https://github.com/koreograf/koreograf/issues/588)) ([3871b84](https://github.com/koreograf/koreograf/commit/3871b841336e83e097b502d17edb13ec9eb6d3d9))
* keep the phone workflow editor usable in landscape ([#590](https://github.com/koreograf/koreograf/issues/590)) ([1a34a07](https://github.com/koreograf/koreograf/commit/1a34a078649dd5e1f90b1e64c55dca4c4798b969))
* make job log retention incremental and non-blocking ([#600](https://github.com/koreograf/koreograf/issues/600)) ([e73d718](https://github.com/koreograf/koreograf/commit/e73d7183f9d6ef9dc6674bf78bc5691cfbe38306))
* raise touch targets to 44px on phones ([#589](https://github.com/koreograf/koreograf/issues/589)) ([13ed2c0](https://github.com/koreograf/koreograf/commit/13ed2c0628e742dd662502da17540a33d317f8e9))
* recover jobs and workflow runs left running after a restart ([#581](https://github.com/koreograf/koreograf/issues/581)) ([675a19e](https://github.com/koreograf/koreograf/commit/675a19ef23936c61bcd1e37aa93e7eb1ebf33893))
* reject state-changing requests without origin or referer ([#616](https://github.com/koreograf/koreograf/issues/616)) ([fa1f5e0](https://github.com/koreograf/koreograf/commit/fa1f5e01ed6e89de3e6479ddd80d69d0de667d76))
* require a token or loopback for metrics by default ([#618](https://github.com/koreograf/koreograf/issues/618)) ([baeaa27](https://github.com/koreograf/koreograf/commit/baeaa27a7fe8606dfc3f8abd65d883b2cb03217a))
* restart the compose service after a daemon restart ([#561](https://github.com/koreograf/koreograf/issues/561)) ([003a56e](https://github.com/koreograf/koreograf/commit/003a56e13f3ab8449417254d61b96ee2cee9aee6))
* stack inspector key/value pairs on narrow screens ([#587](https://github.com/koreograf/koreograf/issues/587)) ([346443a](https://github.com/koreograf/koreograf/commit/346443a340f2b9b9a4478f7cc1abab3e0fb5e1e9))
* stop the template description field clipping text ([#591](https://github.com/koreograf/koreograf/issues/591)) ([6607d89](https://github.com/koreograf/koreograf/commit/6607d89e07348112614fc91cffa15c3e9e03f1ec))

## [0.1.0-alpha.13](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.12...v0.1.0-alpha.13) (2026-11-18)


### Features

* add a dark mode to the web ui ([#549](https://github.com/koreograf/koreograf/issues/549)) ([7545566](https://github.com/koreograf/koreograf/commit/754556603d54876854ecd33b0cd5f9a5c8029508))
* add arrows, type labels and wider hit areas to edges ([#483](https://github.com/koreograf/koreograf/issues/483)) ([d630aa9](https://github.com/koreograf/koreograf/commit/d630aa978c48e3811a8d353d475a9dd2567d384b))
* add job duration and queue metrics ([#547](https://github.com/koreograf/koreograf/issues/547)) ([6a3e013](https://github.com/koreograf/koreograf/commit/6a3e0130981d7ea2c859466497c19a3d88509ff1))
* add per-host run history and metrics ([#550](https://github.com/koreograf/koreograf/issues/550)) ([2ceba74](https://github.com/koreograf/koreograf/commit/2ceba747ad2671d6fccab4a62597c4452413294d))
* add the next workflow step from an output handle ([#481](https://github.com/koreograf/koreograf/issues/481)) ([358a687](https://github.com/koreograf/koreograf/commit/358a687b6022336fcfd2cbf4119daabacf290402))
* add workflow nodes with the full editor ([#458](https://github.com/koreograf/koreograf/issues/458)) ([6e7c9f8](https://github.com/koreograf/koreograf/commit/6e7c9f80459e27e8549707d82054d665c5e6440c))
* connect and delete workflow edges from the keyboard ([#478](https://github.com/koreograf/koreograf/issues/478)) ([7394c08](https://github.com/koreograf/koreograf/commit/7394c08164c64a265ab6becba7ee6a0c6e1395f7))
* edit workflow nodes in one side panel ([#487](https://github.com/koreograf/koreograf/issues/487)) ([6c18cb0](https://github.com/koreograf/koreograf/commit/6c18cb05151ce09a2df2dae32367408ab9d162d8))
* reject conflicting workflow saves ([#496](https://github.com/koreograf/koreograf/issues/496)) ([72e90f5](https://github.com/koreograf/koreograf/commit/72e90f5a7da6a984fd665affb14f7c7af2b09045))
* show read-only node details to workflow viewers ([#492](https://github.com/koreograf/koreograf/issues/492)) ([a9abe6e](https://github.com/koreograf/koreograf/commit/a9abe6e8f6a4db4a305ebdc9df6ae049200d336c))
* show the run path and add cancel, relaunch and history ([#491](https://github.com/koreograf/koreograf/issues/491)) ([8effe0a](https://github.com/koreograf/koreograf/commit/8effe0aa89a0d17b873ed10cc5b897da89e42d86))
* show tool, template and overrides on node cards ([#488](https://github.com/koreograf/koreograf/issues/488)) ([31868bc](https://github.com/koreograf/koreograf/commit/31868bcc5508f65b35af5695f7f80007f70fe85f))
* snap workflow nodes to the grid and add auto-layout ([#495](https://github.com/koreograf/koreograf/issues/495)) ([10593bc](https://github.com/koreograf/koreograf/commit/10593bcbf6e8f9f0db32949911df4e4bbdc8ad68))
* undo and redo changes in the workflow editor ([#489](https://github.com/koreograf/koreograf/issues/489)) ([b6c2ac0](https://github.com/koreograf/koreograf/commit/b6c2ac0becea3d2f90956a874308e4cc909e764a))
* validate the workflow graph while editing ([#485](https://github.com/koreograf/koreograf/issues/485)) ([0b2d1ec](https://github.com/koreograf/koreograf/commit/0b2d1ec245f43e543a667efefe91582c1cc78742))
* zoom, pan and fit the workflow canvas ([#479](https://github.com/koreograf/koreograf/issues/479)) ([8e2d6dd](https://github.com/koreograf/koreograf/commit/8e2d6ddb83ac6a3271d07296e862bc187901c623))


### Bug Fixes

* align the jobs filter controls on one baseline ([#520](https://github.com/koreograf/koreograf/issues/520)) ([2bb21dc](https://github.com/koreograf/koreograf/commit/2bb21dc4022773182fabf837bd618053f94beff7))
* edit existing workflow nodes in an overlay again ([#504](https://github.com/koreograf/koreograf/issues/504)) ([693df46](https://github.com/koreograf/koreograf/commit/693df464cac4c5e96388e4c3580a9ae248c89833))
* finish the narrow workflow layout follow-ups ([#494](https://github.com/koreograf/koreograf/issues/494)) ([6c6e878](https://github.com/koreograf/koreograf/commit/6c6e87823d2f7a6fd7a50d8db0be0c1b0a30a10e))
* finish the workflow unsaved guard follow-ups ([#476](https://github.com/koreograf/koreograf/issues/476)) ([05230f6](https://github.com/koreograf/koreograf/commit/05230f69dad187ee10bccdb7fd0d2133995398ac))
* guard unsaved workflow edits and do not save on launch ([#475](https://github.com/koreograf/koreograf/issues/475)) ([7c404e5](https://github.com/koreograf/koreograf/commit/7c404e5562b65815a6b852ee9cd230bf39c36c06))
* harden host history storage and eviction ([#551](https://github.com/koreograf/koreograf/issues/551)) ([8a25939](https://github.com/koreograf/koreograf/commit/8a25939d1838713394fe67ce6959531c9593ba32))
* hide unfit credentials in the launch dialog ([#516](https://github.com/koreograf/koreograf/issues/516)) ([66a2162](https://github.com/koreograf/koreograf/commit/66a216226ef6090254b8b68b2efd6657b00acc3c))
* ignore router params in the settings banner ([#519](https://github.com/koreograf/koreograf/issues/519)) ([774b238](https://github.com/koreograf/koreograf/commit/774b2380799e8f044fc806b9fdbbe9eb692aa1aa))
* keep browser shortcuts and touch pinch on the canvas ([#480](https://github.com/koreograf/koreograf/issues/480)) ([addc82e](https://github.com/koreograf/koreograf/commit/addc82e39d39660411034677e76b6736e5064a6b))
* keep fan-out edges when the inspector target changes ([#477](https://github.com/koreograf/koreograf/issues/477)) ([91c08d4](https://github.com/koreograf/koreograf/commit/91c08d4e0c9e90e649a269b24854075ededd0c64))
* keep host data paths out of job logs ([#548](https://github.com/koreograf/koreograf/issues/548)) ([e2acf4b](https://github.com/koreograf/koreograf/commit/e2acf4b817add44b60bab363a589acafaa085722))
* keep launch dialog tags and limit visible ([#555](https://github.com/koreograf/koreograf/issues/555)) ([e0ca94f](https://github.com/koreograf/koreograf/commit/e0ca94f6372d0d89628d4380a3a6f0f51f129a5f))
* keep text undo inside the workflow editor fields ([#490](https://github.com/koreograf/koreograf/issues/490)) ([efee85b](https://github.com/koreograf/koreograf/commit/efee85bb58259665cbb22facffba8b14a078d58c))
* keep workflow connect mode on a source release ([#482](https://github.com/koreograf/koreograf/issues/482)) ([7dde7ad](https://github.com/koreograf/koreograf/commit/7dde7adc92a2a627ab22489e082c3d9914d9ad52))
* make one-day dashboard bars readable ([#552](https://github.com/koreograf/koreograf/issues/552)) ([17984f8](https://github.com/koreograf/koreograf/commit/17984f8764b7469c0e55a338f68ec2a9ff407814))
* read padding longhands in the css test ([#523](https://github.com/koreograf/koreograf/issues/523)) ([0d2d94f](https://github.com/koreograf/koreograf/commit/0d2d94ff7b82fd947c87aeebdad702cbff35c5b0))
* scope the playwright test timeouts ([#542](https://github.com/koreograf/koreograf/issues/542)) ([30028b9](https://github.com/koreograf/koreograf/commit/30028b91c095bf5dbeb10b4e4c97536c581abb7b))
* scope workflow validation to the editor ([#486](https://github.com/koreograf/koreograf/issues/486)) ([8be11ea](https://github.com/koreograf/koreograf/commit/8be11eacedfc04ae9f9ef1c5a7e02df87d05deca))
* scroll only the log when jumping to the first failure ([#546](https://github.com/koreograf/koreograf/issues/546)) ([d787d47](https://github.com/koreograf/koreograf/commit/d787d47a0f18d1d23dfb63dc9f3cf5c42b27e86e))
* size the schedule timezone and repeat selects ([#521](https://github.com/koreograf/koreograf/issues/521)) ([54c7d0d](https://github.com/koreograf/koreograf/commit/54c7d0de74522db3fc0c74ec7bd7cf5b43a7653f))
* stabilize the run-state playwright smoke test ([#534](https://github.com/koreograf/koreograf/issues/534)) ([9a3642f](https://github.com/koreograf/koreograf/commit/9a3642f2e50aceb517f5a719a8d23d2f97a18e7e))
* stabilize the runner timing tests ([#533](https://github.com/koreograf/koreograf/issues/533)) ([662f175](https://github.com/koreograf/koreograf/commit/662f1750f88bef2d8d72654635ff10d693ba5e5a))
* stop the focus ring being clipped ([#522](https://github.com/koreograf/koreograf/issues/522)) ([72dc70e](https://github.com/koreograf/koreograf/commit/72dc70eae91c74ddd36eabc13d4aec45d400dd40))
* stop the templates entry column wrapping mid-word ([#553](https://github.com/koreograf/koreograf/issues/553)) ([b116340](https://github.com/koreograf/koreograf/commit/b116340a3535bb404a8567d5486f174ecac58f94))
* stop the workflow description being clipped ([#554](https://github.com/koreograf/koreograf/issues/554)) ([699961b](https://github.com/koreograf/koreograf/commit/699961bf45f70ea754df58428e9aa5827a381fb0))
* stop the workflow editor overflowing on narrow screens ([#493](https://github.com/koreograf/koreograf/issues/493)) ([61f7d07](https://github.com/koreograf/koreograf/commit/61f7d0727d4627ddb35f165534df5e683c39c828))
* translate edge pills and scope the edge hit path ([#484](https://github.com/koreograf/koreograf/issues/484)) ([b131c1c](https://github.com/koreograf/koreograf/commit/b131c1c37823520359ed7a1798a9917dcdb2e8e5))
* use tag pills in the workflow node editor ([#517](https://github.com/koreograf/koreograf/issues/517)) ([2d3fdeb](https://github.com/koreograf/koreograf/commit/2d3fdeb98b507027f397cd1b23d8e3277598bfd9))

## [0.1.0-alpha.12](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.11...v0.1.0-alpha.12) (2026-11-14)


### Features

* add numbered schema migrations with an upgrade test ([#418](https://github.com/koreograf/koreograf/issues/418)) ([0bf20ac](https://github.com/koreograf/koreograf/commit/0bf20ac5d915a0eba3a0f62683fa3e9e2efe6911))
* join the docker socket group without a manual gid ([#443](https://github.com/koreograf/koreograf/issues/443)) ([20aad4e](https://github.com/koreograf/koreograf/commit/20aad4e6d63538f22eed7ec87d1e89bd6bfc46ad))
* serve the http api under /api/v1 and keep /api as an alias ([#423](https://github.com/koreograf/koreograf/issues/423)) ([3c7315f](https://github.com/koreograf/koreograf/commit/3c7315f12240614ade4e07cce37acdac5ebfcc4d))
* serve web assets compressed with etag caching ([#415](https://github.com/koreograf/koreograf/issues/415)) ([5f733c5](https://github.com/koreograf/koreograf/commit/5f733c5927868ce1a3bf8b1f12b1a59f3d42f866))


### Bug Fixes

* clear the drag state after a cancelled connection ([#449](https://github.com/koreograf/koreograf/issues/449)) ([e4d2411](https://github.com/koreograf/koreograf/commit/e4d2411540c8ec33d31ef1c94190f797aa667614))
* walk the data dir without following symlinks ([#445](https://github.com/koreograf/koreograf/issues/445)) ([b581e83](https://github.com/koreograf/koreograf/commit/b581e83aceca213f3c3e286aa55e4392c01ae16d))

## [0.1.0-alpha.11](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.10...v0.1.0-alpha.11) (2026-11-11)


### Bug Fixes

* pass the project scm credential to the galaxy step of jobs ([#403](https://github.com/koreograf/koreograf/issues/403)) ([f9eb428](https://github.com/koreograf/koreograf/commit/f9eb4288af0ee4031afdb9df3940da7990569be7))
* stop blocking tokio workers in the postgresql backend ([#405](https://github.com/koreograf/koreograf/issues/405)) ([1588a56](https://github.com/koreograf/koreograf/commit/1588a56ab6cd3bf33bd99e63a73a9838cdecd553))

## [0.1.0-alpha.10](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.9...v0.1.0-alpha.10) (2026-11-10)


### Features

* add a postgresql backend foundation ([#301](https://github.com/koreograf/koreograf/issues/301)) ([12eaa16](https://github.com/koreograf/koreograf/commit/12eaa16e6b49887c93c44afe8ae518c607107718))
* add optional read-only llm assistant chat ([#309](https://github.com/koreograf/koreograf/issues/309)) ([#369](https://github.com/koreograf/koreograf/issues/369)) ([053ee6f](https://github.com/koreograf/koreograf/commit/053ee6f879eff05e4241d8662e83de53583bac0e))
* add optional token auth for metrics ([#347](https://github.com/koreograf/koreograf/issues/347)) ([2b1b496](https://github.com/koreograf/koreograf/commit/2b1b4960d44d5dad1c00f61a3bcd5a08a622de51))
* add the postgresql migration wizard ([#300](https://github.com/koreograf/koreograf/issues/300)) ([#372](https://github.com/koreograf/koreograf/issues/372)) ([6977645](https://github.com/koreograf/koreograf/commit/697764592929c9026e6e4fe75883abe2bfe03f92))
* add workflow nodes from a context menu ([#365](https://github.com/koreograf/koreograf/issues/365)) ([2705ea2](https://github.com/koreograf/koreograf/commit/2705ea2899f47d71bce945facc7b4ba52f266830))
* back up and migrate databases on the postgres backend ([#313](https://github.com/koreograf/koreograf/issues/313)) ([893ea0a](https://github.com/koreograf/koreograf/commit/893ea0a09790fc1f3ebaafe08f6f478fb396127b))
* confirm opentofu apply launches ([#356](https://github.com/koreograf/koreograf/issues/356)) ([2aad266](https://github.com/koreograf/koreograf/commit/2aad2664c0595bc038d6698361fa6f413dc50fd4))
* connect workflow edges from a node menu ([#364](https://github.com/koreograf/koreograf/issues/364)) ([0c18c5b](https://github.com/koreograf/koreograf/commit/0c18c5b3c48210f2ea51ff8351d913c84a03b0de))
* create schedules from the schedules page and a template ([#325](https://github.com/koreograf/koreograf/issues/325)) ([#359](https://github.com/koreograf/koreograf/issues/359)) ([3e5a22c](https://github.com/koreograf/koreograf/commit/3e5a22cf40dbf6f83c6697f23eb0392f5df5386e))
* finish the llm assistant settings, tools, and writes ([#309](https://github.com/koreograf/koreograf/issues/309)) ([#370](https://github.com/koreograf/koreograf/issues/370)) ([1107136](https://github.com/koreograf/koreograf/commit/1107136274535078d1c5f6e61ab61bed4fcdcf8f))
* give job containers the controller CA bundle ([5cf6232](https://github.com/koreograf/koreograf/commit/5cf623293c417bdfc258125da658501bf618fe5d))
* port credentials and projects to the postgres backend ([#302](https://github.com/koreograf/koreograf/issues/302)) ([28b9762](https://github.com/koreograf/koreograf/commit/28b9762502efb243a49b76c7c443dcd07aff992b))
* port jobs and their output to the postgres backend ([#312](https://github.com/koreograf/koreograf/issues/312)) ([1c12f8a](https://github.com/koreograf/koreograf/commit/1c12f8adae2b9596ce91f81616791c088b1e6999))
* port templates and schedules to the postgres backend ([#303](https://github.com/koreograf/koreograf/issues/303)) ([59de955](https://github.com/koreograf/koreograf/commit/59de955a6cdbcb4324a8ee35ad74f893b8ecc52a))
* port users and the overview to the postgres backend ([#311](https://github.com/koreograf/koreograf/issues/311)) ([032059e](https://github.com/koreograf/koreograf/commit/032059ecca80cf43ab4dd4d54eb353fb342de743))
* port workflows and hook delivery to the postgres backend ([#310](https://github.com/koreograf/koreograf/issues/310)) ([b086887](https://github.com/koreograf/koreograf/commit/b08688703186b595133171d6a971ea989e738127))
* publish deb and rpm packages ([#299](https://github.com/koreograf/koreograf/issues/299)) ([e447024](https://github.com/koreograf/koreograf/commit/e4470244d17366a789bfcfd4f14b05b6147245f2))
* put settings into tab groups ([#367](https://github.com/koreograf/koreograf/issues/367)) ([f011f87](https://github.com/koreograf/koreograf/commit/f011f87ef62b77b6df27eca48ef2db1fff2cdda0))
* put workflow schedules and danger zone in tabs ([#363](https://github.com/koreograf/koreograf/issues/363)) ([5c1fc7b](https://github.com/koreograf/koreograf/commit/5c1fc7bf735c1f842c379dc131e8d02d62002de2))
* throttle repeated failed sign-ins ([#349](https://github.com/koreograf/koreograf/issues/349)) ([4aa106d](https://github.com/koreograf/koreograf/commit/4aa106d9e2fc32231098f268fee3cb61e99da3e3))


### Bug Fixes

* **deps:** update debian:bookworm-slim docker digest to 734a72b ([#295](https://github.com/koreograf/koreograf/issues/295)) ([8570279](https://github.com/koreograf/koreograf/commit/8570279e48d07221129b785d8e118f83e5cdf4fe))
* **deps:** update rust:1.99.1-alpine docker digest to 44819b2 ([#296](https://github.com/koreograf/koreograf/issues/296)) ([e6ba2ae](https://github.com/koreograf/koreograf/commit/e6ba2ae44d7c7056e65dc421214b468a56a817a4))
* **deps:** update the docker cli to 29.9.3 ([#298](https://github.com/koreograf/koreograf/issues/298)) ([d4f50f6](https://github.com/koreograf/koreograf/commit/d4f50f60d8851ff2f266d9515f2fdd43e4135190))
* gate launch extra vars on prompt or options ([#348](https://github.com/koreograf/koreograf/issues/348)) ([3345c4b](https://github.com/koreograf/koreograf/commit/3345c4bf7caa647a57cd024b84dd297cb8d557a1))
* guide empty states and contain long job logs ([#362](https://github.com/koreograf/koreograf/issues/362)) ([d440de7](https://github.com/koreograf/koreograf/commit/d440de7364177202b8f1763d4a4a83a9242ce3e3))
* harden names and hide disabled sign-in state ([#338](https://github.com/koreograf/koreograf/issues/338)) ([#353](https://github.com/koreograf/koreograf/issues/353)) ([6b239c1](https://github.com/koreograf/koreograf/commit/6b239c17a716947368814a0f2788be2212c29c77))
* ignore the read-only fields on settings updates ([#342](https://github.com/koreograf/koreograf/issues/342)) ([9f8a2e2](https://github.com/koreograf/koreograf/commit/9f8a2e2c399d02b211f6424830ac2fd5ea6a8ecf))
* keep dirty guard on inventory source edits ([#323](https://github.com/koreograf/koreograf/issues/323)) ([#357](https://github.com/koreograf/koreograf/issues/357)) ([9416edb](https://github.com/koreograf/koreograf/commit/9416edb3dcb0ff54e0dcf1f7c0efd96dc26b4b55))
* load each page once with a loading skeleton ([#324](https://github.com/koreograf/koreograf/issues/324)) ([#358](https://github.com/koreograf/koreograf/issues/358)) ([7da0ea6](https://github.com/koreograf/koreograf/commit/7da0ea62ed86c3fc92f1af73e3ee1abe7188c1b6))
* navigate on first menu click with overlay open ([#350](https://github.com/koreograf/koreograf/issues/350)) ([5c63b67](https://github.com/koreograf/koreograf/commit/5c63b67049e4a34cff3552c4f5692a6cef04153e))
* polish ui details from the audit ([#329](https://github.com/koreograf/koreograf/issues/329)) ([#360](https://github.com/koreograf/koreograf/issues/360)) ([dbc3183](https://github.com/koreograf/koreograf/commit/dbc3183f9d8e7704c439051774dc04ebf3961741))
* prevent a double job from the launch dialog ([#321](https://github.com/koreograf/koreograf/issues/321)) ([#354](https://github.com/koreograf/koreograf/issues/354)) ([df43835](https://github.com/koreograf/koreograf/commit/df438358a560d6573c3536a81579cfac14b2a99f))
* raise muted text contrast to wcag aa ([#328](https://github.com/koreograf/koreograf/issues/328)) ([#355](https://github.com/koreograf/koreograf/issues/355)) ([561428b](https://github.com/koreograf/koreograf/commit/561428b078f0a53ac0b4e4c3066363f079a8ef44))
* reject cross-origin api writes ([#343](https://github.com/koreograf/koreograf/issues/343)) ([1108f08](https://github.com/koreograf/koreograf/commit/1108f081646353b103944547ff38d553163d78ba))
* reject far-future schedule starts ([#361](https://github.com/koreograf/koreograf/issues/361)) ([#368](https://github.com/koreograf/koreograf/issues/368)) ([43ef822](https://github.com/koreograf/koreograf/commit/43ef82272ec2c7cc25d22cbd29daf091c140fec9))
* restore overlay focus and raise click targets ([#330](https://github.com/koreograf/koreograf/issues/330)) ([#351](https://github.com/koreograf/koreograf/issues/351)) ([6b46894](https://github.com/koreograf/koreograf/commit/6b46894507ffdca54330b03bb4947e8626b75561))
* seed demo and curated environments on postgres ([#332](https://github.com/koreograf/koreograf/issues/332)) ([68c7e8b](https://github.com/koreograf/koreograf/commit/68c7e8b4214ed5de794ac08e9911cd7c6497c379))
* ship a minimal shell for file git in the image ([#318](https://github.com/koreograf/koreograf/issues/318)) ([#345](https://github.com/koreograf/koreograf/issues/345)) ([066eb07](https://github.com/koreograf/koreograf/commit/066eb07dbe4ca1c7c9037253ebe4e4f7a26bb281))
* show an error page when a route fails ([#352](https://github.com/koreograf/koreograf/issues/352)) ([de87579](https://github.com/koreograf/koreograf/commit/de875796df189087da2658ded5fd6ffa890f6fac))
* sign in through ldap on postgresql ([#339](https://github.com/koreograf/koreograf/issues/339)) ([8b8eecf](https://github.com/koreograf/koreograf/commit/8b8eecf6f37070c0dd909258f3e50093146606d8))
* stack tables into cards on narrow windows ([#327](https://github.com/koreograf/koreograf/issues/327)) ([#344](https://github.com/koreograf/koreograf/issues/344)) ([cd96ecc](https://github.com/koreograf/koreograf/commit/cd96ecc12c2fe5bab7e6a59c37d1aff73f771456))
* unify project path and foreign id errors ([#336](https://github.com/koreograf/koreograf/issues/336)) ([#346](https://github.com/koreograf/koreograf/issues/346)) ([77045e2](https://github.com/koreograf/koreograf/commit/77045e2b5331d4dc8c069eb3390343a56bb4b8a9))

## [0.1.0-alpha.9](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.8...v0.1.0-alpha.9) (2026-11-06)


### Features

* add a stdio MCP subcommand ([#289](https://github.com/koreograf/koreograf/issues/289)) ([e9a0013](https://github.com/koreograf/koreograf/commit/e9a0013612a74611d7d0835e0ca31c4acedcfec5))
* add personal api tokens for bearer auth ([#287](https://github.com/koreograf/koreograf/issues/287)) ([c82fa1f](https://github.com/koreograf/koreograf/commit/c82fa1f5f2af2333378978d0fbcd8e1671aa968b))
* serve mcp over http ([#290](https://github.com/koreograf/koreograf/issues/290)) ([7de4181](https://github.com/koreograf/koreograf/commit/7de41818b432dacdaaf9cdda1ffa23f35cab78f5))


### Bug Fixes

* give the job container a passwd entry for its uid ([6dcc15c](https://github.com/koreograf/koreograf/commit/6dcc15c673ac21a1cfffe6467927b1dd9f11d432))

## [0.1.0-alpha.8](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.7...v0.1.0-alpha.8) (2026-11-05)


### ⚠ BREAKING CHANGES

* existing Docker installs must add the socket group with group_add, a saved local runner mode is switched to docker, and templates without an environment use the seeded default per tool.

### Features

* add dashboard tab with job charts ([#273](https://github.com/koreograf/koreograf/issues/273)) ([#275](https://github.com/koreograf/koreograf/issues/275)) ([026ac86](https://github.com/koreograf/koreograf/commit/026ac86d18371e46fbddac2306e48e551fda0490))
* add edit overlays for credentials and admin objects ([#243](https://github.com/koreograf/koreograf/issues/243)) ([680a540](https://github.com/koreograf/koreograf/commit/680a540509ea7d7d0121dca9293871b7cd0590e3))
* add edit overlays for projects and inventories ([#244](https://github.com/koreograf/koreograf/issues/244)) ([48c6684](https://github.com/koreograf/koreograf/commit/48c6684a6f2809863f3f50c13cc246c752ed6ce3))
* add paging and filters to the job list ([#232](https://github.com/koreograf/koreograf/issues/232)) ([a8bf839](https://github.com/koreograf/koreograf/commit/a8bf839ab950cbed14bf5d97fccaee9aa74bebc3))
* add the job output summary and search ([#230](https://github.com/koreograf/koreograf/issues/230)) ([#233](https://github.com/koreograf/koreograf/issues/233)) ([3cac44d](https://github.com/koreograf/koreograf/commit/3cac44d245b92a43bffc42cd73c75bde9f9b7460))
* create workflows in an overlay ([#249](https://github.com/koreograf/koreograf/issues/249)) ([f388fd2](https://github.com/koreograf/koreograf/commit/f388fd204abf93275f9c8019876994d8aa1ad2c1))
* default execution environments per tool ([#224](https://github.com/koreograf/koreograf/issues/224)) ([#225](https://github.com/koreograf/koreograf/issues/225)) ([fbafd60](https://github.com/koreograf/koreograf/commit/fbafd607f0670bf77545ec16da75217e4daee3ef))
* drop variables column from inventory tables ([#266](https://github.com/koreograf/koreograf/issues/266)) ([3b3bd56](https://github.com/koreograf/koreograf/commit/3b3bd56d49c08ed11ef245247cc8b65ffbc847e4))
* edit templates in a tabbed overlay ([#248](https://github.com/koreograf/koreograf/issues/248)) ([5f906de](https://github.com/koreograf/koreograf/commit/5f906de1d2076cbf42324225cb317271494440f3))
* explain token access in the git project credential ([#267](https://github.com/koreograf/koreograf/issues/267)) ([dbd7e7e](https://github.com/koreograf/koreograf/commit/dbd7e7ed1b8b9320fe7aaa1679d408bf7fda6245))
* move the remaining small forms into overlays ([#245](https://github.com/koreograf/koreograf/issues/245)) ([f14847e](https://github.com/koreograf/koreograf/commit/f14847e64c97de03bc81ef017123bed409c422f5))
* offer credential kinds per tool in templates ([#237](https://github.com/koreograf/koreograf/issues/237)) ([#251](https://github.com/koreograf/koreograf/issues/251)) ([42d7113](https://github.com/koreograf/koreograf/commit/42d7113d08f9434b093e0eb448e8ea12f8a0f123))
* preflight the runner tools and recommend installs ([#257](https://github.com/koreograf/koreograf/issues/257)) ([ae83a1f](https://github.com/koreograf/koreograf/commit/ae83a1f02e04bc1550827b38cbb78a1907fb2005))
* regroup the sidebar and rename runtime entry ([#228](https://github.com/koreograf/koreograf/issues/228)) ([97df6d6](https://github.com/koreograf/koreograf/commit/97df6d6a3feccc661116d0a7f996e90b8f57dd62))
* restore and import a non-Docker installation ([#241](https://github.com/koreograf/koreograf/issues/241)) ([#263](https://github.com/koreograf/koreograf/issues/263)) ([c383715](https://github.com/koreograf/koreograf/commit/c383715c69195b915fc7fb82ec71f57ebf83d1c1))
* seed curated default execution environments ([#239](https://github.com/koreograf/koreograf/issues/239)) ([#259](https://github.com/koreograf/koreograf/issues/259)) ([d0debd5](https://github.com/koreograf/koreograf/commit/d0debd5b08c559c92e8b292c0bda6457cbb6f0f9))
* show inventory variables as yaml and json ([#274](https://github.com/koreograf/koreograf/issues/274)) ([04c2586](https://github.com/koreograf/koreograf/commit/04c2586aed005750b93eb311e06f6f332bb3f16e))
* show the running build in the ui ([#279](https://github.com/koreograf/koreograf/issues/279)) ([07f9375](https://github.com/koreograf/koreograf/commit/07f9375e9dc2673c9132dfe3aa1c4ba6db01a568))
* slim and harden the container image ([#242](https://github.com/koreograf/koreograf/issues/242)) ([75ceb88](https://github.com/koreograf/koreograf/commit/75ceb881d7acf69c51c2c22829463c71a3246fc2))
* trust company CAs from a mounted directory ([#277](https://github.com/koreograf/koreograf/issues/277)) ([676a140](https://github.com/koreograf/koreograf/commit/676a140537d24cd22def9049b733f2393c3b9d94))


### Bug Fixes

* apply form control style to every dialog ([#246](https://github.com/koreograf/koreograf/issues/246)) ([#250](https://github.com/koreograf/koreograf/issues/250)) ([042c39e](https://github.com/koreograf/koreograf/commit/042c39e9ff1d68f04ddf34a3d2bdf734797bf0b0))
* confirm and label credential actions ([#256](https://github.com/koreograf/koreograf/issues/256)) ([4888010](https://github.com/koreograf/koreograf/commit/4888010f16506635b4271c3060ee1fe1e808f562))
* grant contents write to the called release workflow ([#280](https://github.com/koreograf/koreograf/issues/280)) ([3e0d546](https://github.com/koreograf/koreograf/commit/3e0d546b0fa634156d9531452e4a0686d721c3f5))
* keep edit overlay tabs still between panels ([#271](https://github.com/koreograf/koreograf/issues/271)) ([349aadc](https://github.com/koreograf/koreograf/commit/349aadcb2d3064d61da6fe8af8621e23aa5bda91))
* show template vault credentials as searchable pills ([#260](https://github.com/koreograf/koreograf/issues/260)) ([400f206](https://github.com/koreograf/koreograf/commit/400f206cce5b16c3270b5bb7a7e501c82de64bf2))

## [0.1.0-alpha.7](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.6...v0.1.0-alpha.7) (2026-11-02)


### ⚠ BREAKING CHANGES

* page and search inventory hosts ([#163](https://github.com/koreograf/koreograf/issues/163))

### Features

* add an optional network to execution environments ([#191](https://github.com/koreograf/koreograf/issues/191)) ([9129e96](https://github.com/koreograf/koreograf/commit/9129e9602f6b2a01759ae42939abc68f286a36a2))
* add launch with options for templates without prompts ([#189](https://github.com/koreograf/koreograf/issues/189)) ([ba99433](https://github.com/koreograf/koreograf/commit/ba99433dac724820cd41c855eaed1fb45c4c196d))
* add plain NetBox groups, context and preview ([#162](https://github.com/koreograf/koreograf/issues/162)) ([#203](https://github.com/koreograf/koreograf/issues/203)) ([1030055](https://github.com/koreograf/koreograf/commit/1030055ba9dd1068c60117445b993c63a754819d))
* edit a project name, source, and revision ([#195](https://github.com/koreograf/koreograf/issues/195)) ([6fc9241](https://github.com/koreograf/koreograf/commit/6fc92417621a6b8c3d97b85bf9537485353b1daf))
* edit inventory sources and rename inventories ([#198](https://github.com/koreograf/koreograf/issues/198)) ([903cc0c](https://github.com/koreograf/koreograf/commit/903cc0c7dbc11331899dcf0a0684d58ca53ee78d))
* explain NetBox errors and add a test connection ([#186](https://github.com/koreograf/koreograf/issues/186)) ([b1efcde](https://github.com/koreograf/koreograf/commit/b1efcdefe3cfc0dbcbcff76d00ae107a4c907615))
* include the git commit in the reported version ([#166](https://github.com/koreograf/koreograf/issues/166)) ([237b613](https://github.com/koreograf/koreograf/commit/237b613f91a36a529ac4a2a634825344f05b104d))
* page and search inventory hosts ([#163](https://github.com/koreograf/koreograf/issues/163)) ([afa5a99](https://github.com/koreograf/koreograf/commit/afa5a99ac996e747087429603546a7ef71f5295c))
* scope execution environments to a tool ([#222](https://github.com/koreograf/koreograf/issues/222)) ([50d733f](https://github.com/koreograf/koreograf/commit/50d733fc3a989743e054c9ba7a7a7c97b4968676))
* show inventory host and group details ([#201](https://github.com/koreograf/koreograf/issues/201)) ([daadd7d](https://github.com/koreograf/koreograf/commit/daadd7ded03927bf288e68ba6aecf25908c731f1))
* use a source control credential for project sync ([#205](https://github.com/koreograf/koreograf/issues/205)) ([421effa](https://github.com/koreograf/koreograf/commit/421effa1a45b1b6401695f51a35b82295c75befc))
* use NetBox credentials in inventory sources ([#161](https://github.com/koreograf/koreograf/issues/161)) ([#202](https://github.com/koreograf/koreograf/issues/202)) ([3daa187](https://github.com/koreograf/koreograf/commit/3daa187d3e8cc2034585c43ed84f76fc3aa09fb9))


### Bug Fixes

* add skip link, sign-in autofocus and restore language focus ([#180](https://github.com/koreograf/koreograf/issues/180)) ([2ce068d](https://github.com/koreograf/koreograf/commit/2ce068d57631daad190eda699b60eda064eb3b97))
* correct workflow editor labels and keyboard support ([#190](https://github.com/koreograf/koreograf/issues/190)) ([7650bf8](https://github.com/koreograf/koreograf/commit/7650bf8334e8e4adb5bf0213ac64ed29c5db7a15))
* delete auto-created netbox credentials with their inventory ([d271def](https://github.com/koreograf/koreograf/commit/d271defdc6736ab30bba6c53f04a07406882ccb4))
* **deps:** pin dependencies ([#192](https://github.com/koreograf/koreograf/issues/192)) ([63bdb88](https://github.com/koreograf/koreograf/commit/63bdb88e230b4891dd4737672f669ac0dbd74da0))
* **deps:** update cargo non-major ([#200](https://github.com/koreograf/koreograf/issues/200)) ([2dc7a32](https://github.com/koreograf/koreograf/commit/2dc7a329bde88a56b687fd3c94aa704d357b355c))
* **deps:** update debian:bookworm-slim docker digest to 99c0b25 ([#193](https://github.com/koreograf/koreograf/issues/193)) ([0ae9cc1](https://github.com/koreograf/koreograf/commit/0ae9cc192fac02b753529e5ddf9c4b790214af47))
* **deps:** update rust to v1.99.1 ([#217](https://github.com/koreograf/koreograf/issues/217)) ([47eb612](https://github.com/koreograf/koreograf/commit/47eb61241a4c2da29ab814239e47bf7d4dcacec6))
* drop stale renders, preselect a useful team, align NetBox checks ([#185](https://github.com/koreograf/koreograf/issues/185)) ([563c27e](https://github.com/koreograf/koreograf/commit/563c27e5c682441246e24b065c9cf468360b53c3))
* explain how webhook calls can start jobs on a default install ([02bbf89](https://github.com/koreograf/koreograf/commit/02bbf893b8537f22e90d3176e27e41869b5d3b53))
* guard auto credential cleanup against json references ([51b3e6e](https://github.com/koreograf/koreograf/commit/51b3e6ede6176e9171acc24771bd1c10b337f85c))
* keep git checkouts usable with the Docker socket ([#206](https://github.com/koreograf/koreograf/issues/206)) ([20af3b9](https://github.com/koreograf/koreograf/commit/20af3b94b1bc4155ea0783cc421fd7c54d8856f1))
* let pages shrink on narrow windows without horizontal scroll ([#183](https://github.com/koreograf/koreograf/issues/183)) ([534baa2](https://github.com/koreograf/koreograf/commit/534baa29ebf3d30bdf571931e8bafc30a116ed56))
* localize the job log gap and keep the duration current ([#188](https://github.com/koreograf/koreograf/issues/188)) ([dc67aea](https://github.com/koreograf/koreograf/commit/dc67aea0f23aa2d83c4f7d5b2d0cb452b0d112d9))
* make overlay dialogs keyboard-modal with focus trap ([#181](https://github.com/koreograf/koreograf/issues/181)) ([bc382f0](https://github.com/koreograf/koreograf/commit/bc382f096ca72a88531a02e85cf185225f23ae13))
* name deleted objects and separate danger buttons ([#150](https://github.com/koreograf/koreograf/issues/150)) ([#187](https://github.com/koreograf/koreograf/issues/187)) ([0006bbd](https://github.com/koreograf/koreograf/commit/0006bbd778044a871396d6854b976c6e7db489ff))
* refuse to delete an inventory that templates still use ([81c6256](https://github.com/koreograf/koreograf/commit/81c6256134484f9061264599fc49a676bd6abe75))
* reject launching an ansible template without an inventory ([e715520](https://github.com/koreograf/koreograf/commit/e715520103cf674b937c9c5dcebbae9ceb7be67f))
* reject unknown JSON fields in request bodies ([#156](https://github.com/koreograf/koreograf/issues/156)) ([33feacd](https://github.com/koreograf/koreograf/commit/33feacd57adf81c52bf80d78f2319cac0b8012d3))
* reject workflow hook deliveries when local runs are admin-only ([d9da27b](https://github.com/koreograf/koreograf/commit/d9da27bbfea3b79cbcb109460e0d97b22acd1ae5))
* report LDAP outages as 503 and cap NetBox connect timeout ([ba3b6c0](https://github.com/koreograf/koreograf/commit/ba3b6c01a7f2c384e1d2303ce63cb121004cc991))
* save the playbook path shown in the template form ([dfc3535](https://github.com/koreograf/koreograf/commit/dfc35357999c8ebd26b134b8f49029def248998e)), closes [#147](https://github.com/koreograf/koreograf/issues/147)
* scope reference scan to team and cover guard with a test ([ef58d2a](https://github.com/koreograf/koreograf/commit/ef58d2ace2c687ba05120a86060f3b69a9a3c377))
* shift schedule runs out of daylight saving gaps ([ca5e53d](https://github.com/koreograf/koreograf/commit/ca5e53d3e29f02bc6cce48bd32d77ff2561f7a03))
* show errors next to their field and stop banner stacking ([#182](https://github.com/koreograf/koreograf/issues/182)) ([90f9af5](https://github.com/koreograf/koreograf/commit/90f9af50dde12ca8d38b3e3b92887a88c567a072))
* tighten validation for inventories, settings, names, secret key ([#184](https://github.com/koreograf/koreograf/issues/184)) ([03af82e](https://github.com/koreograf/koreograf/commit/03af82eb3130cd818e92d88278d22062a0ff8544))
* unblock navigation from unchanged forms ([#207](https://github.com/koreograf/koreograf/issues/207)) ([#208](https://github.com/koreograf/koreograf/issues/208)) ([d74444b](https://github.com/koreograf/koreograf/commit/d74444bb1096bd4bf88e056fb59d13d1032757e5))
* unify overlay dialogs and guard unsaved changes ([#165](https://github.com/koreograf/koreograf/issues/165)) ([#204](https://github.com/koreograf/koreograf/issues/204)) ([7f89b40](https://github.com/koreograf/koreograf/commit/7f89b40c9398f296ce5d2e71216bc4e698c630a1))

## [0.1.0-alpha.6](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.5...v0.1.0-alpha.6) (2026-10-28)


### Features

* add an end-to-end test harness ([#115](https://github.com/koreograf/koreograf/issues/115)) ([9a377a8](https://github.com/koreograf/koreograf/commit/9a377a82142dcc0514701c9f6916b1cd684a1a31)), closes [#27](https://github.com/koreograf/koreograf/issues/27)
* add standard response headers ([#106](https://github.com/koreograf/koreograf/issues/106)) ([59a7e22](https://github.com/koreograf/koreograf/commit/59a7e22d4516b2f061556fe8c34ed2a943a1d103))
* ask for launch options before a job starts ([#111](https://github.com/koreograf/koreograf/issues/111)) ([e7a2879](https://github.com/koreograf/koreograf/commit/e7a2879ff769e7b97ce8fb0ef6c1211e9291bfec)), closes [#21](https://github.com/koreograf/koreograf/issues/21)
* expose the version via --version, image labels and the API ([#128](https://github.com/koreograf/koreograf/issues/128)) ([57c4492](https://github.com/koreograf/koreograf/commit/57c44928e88c02c873d6975d16ff345956fc5fbb)), closes [#94](https://github.com/koreograf/koreograf/issues/94)
* polish forms, timestamps and dangerous actions ([#118](https://github.com/koreograf/koreograf/issues/118)) ([143b482](https://github.com/koreograf/koreograf/commit/143b4824d29b0caf3a01c182485fe470b3825c09)), closes [#33](https://github.com/koreograf/koreograf/issues/33)
* relaunch a canceled job from its parameters ([#116](https://github.com/koreograf/koreograf/issues/116)) ([6d8bd73](https://github.com/koreograf/koreograf/commit/6d8bd738f35021dc0b5dd7829e6d99f28a72c347)), closes [#29](https://github.com/koreograf/koreograf/issues/29)
* set Secure on the session cookie behind TLS ([#107](https://github.com/koreograf/koreograf/issues/107)) ([c571e9d](https://github.com/koreograf/koreograf/commit/c571e9d5ffddb124765d1375576f74d97a9eeb5a))
* warn when an Ansible tag filter matches no tasks ([#117](https://github.com/koreograf/koreograf/issues/117)) ([d071ac2](https://github.com/koreograf/koreograf/commit/d071ac26efc2fe8475ad4615e642bf90da54f431)), closes [#31](https://github.com/koreograf/koreograf/issues/31)
* warn when certificate checks are off and add a CA file ([#105](https://github.com/koreograf/koreograf/issues/105)) ([edd21c0](https://github.com/koreograf/koreograf/commit/edd21c0286410c0f4dd43eaba45e541d38b7f288))


### Bug Fixes

* check cleanup file names once in the demo role ([#100](https://github.com/koreograf/koreograf/issues/100)) ([c7c04a8](https://github.com/koreograf/koreograf/commit/c7c04a8c10c01c4b382537beb40bcac3cde2830a))
* check downloads, drop root, and bind compose to localhost ([#101](https://github.com/koreograf/koreograf/issues/101)) ([790aa48](https://github.com/koreograf/koreograf/commit/790aa48e85dc7d525a2cb9bf4a4eb571c770e17e))
* check team membership before starting a scheduled run ([#127](https://github.com/koreograf/koreograf/issues/127)) ([8000616](https://github.com/koreograf/koreograf/commit/80006168d0fb82f75d572fc2d313e070ceb63bcf)), closes [#74](https://github.com/koreograf/koreograf/issues/74)
* count jobs that finish before execution ([#120](https://github.com/koreograf/koreograf/issues/120)) ([6fffff3](https://github.com/koreograf/koreograf/commit/6fffff3bfb1aa5fba8d62d997938470ba640611c)), closes [#47](https://github.com/koreograf/koreograf/issues/47)
* distinguish JSON body errors ([#123](https://github.com/koreograf/koreograf/issues/123)) ([e1d2501](https://github.com/koreograf/koreograf/commit/e1d2501291583f49da10aca41171bb80ab3782cb)), closes [#52](https://github.com/koreograf/koreograf/issues/52)
* keep a missed schedule run when starting it fails ([#125](https://github.com/koreograf/koreograf/issues/125)) ([5551a92](https://github.com/koreograf/koreograf/commit/5551a92e668ced2f5ff537e28d116c98f383c270)), closes [#71](https://github.com/koreograf/koreograf/issues/71)
* keep opentofu state for the team and template ([#109](https://github.com/koreograf/koreograf/issues/109)) ([17d4661](https://github.com/koreograf/koreograf/commit/17d466170179de186e34b2f573fe82c207e59202)), closes [#18](https://github.com/koreograf/koreograf/issues/18)
* keep the start and end of job output ([#110](https://github.com/koreograf/koreograf/issues/110)) ([95cab85](https://github.com/koreograf/koreograf/commit/95cab85e3de2fb0caad2a7ea223adb81c57a597e)), closes [#19](https://github.com/koreograf/koreograf/issues/19)
* launch scheduled runs as the user who last edited the schedule ([#126](https://github.com/koreograf/koreograf/issues/126)) ([d73ae76](https://github.com/koreograf/koreograf/commit/d73ae768c519533e7890065e2f8d632bc09f2752)), closes [#73](https://github.com/koreograf/koreograf/issues/73)
* limit description length to 1000 characters ([#108](https://github.com/koreograf/koreograf/issues/108)) ([7b5adcf](https://github.com/koreograf/koreograf/commit/7b5adcf340dbbdc875b926f6c58385706079b506))
* log the reason when an image pull fails ([#133](https://github.com/koreograf/koreograf/issues/133)) ([4cf8792](https://github.com/koreograf/koreograf/commit/4cf87921cfcc11b00bb48a6ad7728653ccfce561)), closes [#99](https://github.com/koreograf/koreograf/issues/99)
* mark the real failure in the job log ([#113](https://github.com/koreograf/koreograf/issues/113)) ([4f69833](https://github.com/koreograf/koreograf/commit/4f69833921c715b7d3101596f80aadb0a364170b)), closes [#23](https://github.com/koreograf/koreograf/issues/23)
* mount execution environments from the daemon data path ([#129](https://github.com/koreograf/koreograf/issues/129)) ([106bcd1](https://github.com/koreograf/koreograf/commit/106bcd150713f76a80ba420ac4a202d17183eca9)), closes [#95](https://github.com/koreograf/koreograf/issues/95)
* reap orphaned job processes with tini ([#119](https://github.com/koreograf/koreograf/issues/119)) ([99df0e9](https://github.com/koreograf/koreograf/commit/99df0e9787375c91223315062a0f53c6ea2b6041)), closes [#46](https://github.com/koreograf/koreograf/issues/46)
* run execution environments as the job directory owner ([#130](https://github.com/koreograf/koreograf/issues/130)) ([6d29c98](https://github.com/koreograf/koreograf/commit/6d29c9868b7092e4e2f2c0f10a620276cbe2a383)), closes [#96](https://github.com/koreograf/koreograf/issues/96)
* say when the username or password is wrong ([#114](https://github.com/koreograf/koreograf/issues/114)) ([c2ef369](https://github.com/koreograf/koreograf/commit/c2ef369debbba70ddfc790b119749389df1739b8)), closes [#26](https://github.com/koreograf/koreograf/issues/26)
* show an error when the playbook path is empty ([#112](https://github.com/koreograf/koreograf/issues/112)) ([ef57492](https://github.com/koreograf/koreograf/commit/ef57492812440b26cede97f30811d4e385f15656)), closes [#22](https://github.com/koreograf/koreograf/issues/22)
* use the directory name for LDAP accounts ([#121](https://github.com/koreograf/koreograf/issues/121)) ([9ac6b0f](https://github.com/koreograf/koreograf/commit/9ac6b0fc8e6fddba57866611ccc2057db6247e3c)), closes [#50](https://github.com/koreograf/koreograf/issues/50)
* validate netbox addresses as IpAddr before writing ansible_host ([#124](https://github.com/koreograf/koreograf/issues/124)) ([d351ee1](https://github.com/koreograf/koreograf/commit/d351ee1e3a7ba7fa8f53a5825b61fe7340c06789)), closes [#69](https://github.com/koreograf/koreograf/issues/69)
* warn when auto mode ignores an environment ([#131](https://github.com/koreograf/koreograf/issues/131)) ([18802f6](https://github.com/koreograf/koreograf/commit/18802f6769118f99eb7a73d3c09b636574e5b41b)), closes [#97](https://github.com/koreograf/koreograf/issues/97)

## [0.1.0-alpha.5](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.4...v0.1.0-alpha.5) (2026-10-26)


### Bug Fixes

* allow editing a schedule with an old start date ([#75](https://github.com/koreograf/koreograf/issues/75)) ([05be71d](https://github.com/koreograf/koreograf/commit/05be71d11c392c8d9df3a0d2d4c95ef234cf7d4f)), closes [#72](https://github.com/koreograf/koreograf/issues/72)
* **deps:** pin debian docker tag to 7ff6ba3 ([#77](https://github.com/koreograf/koreograf/issues/77)) ([5e8acfd](https://github.com/koreograf/koreograf/commit/5e8acfdc04e669d632b0d44393a54eaf5d38a3ea))
* **deps:** update cargo non-major ([#87](https://github.com/koreograf/koreograf/issues/87)) ([4e0bdd5](https://github.com/koreograf/koreograf/commit/4e0bdd575ae64a10c204a39aafde6551bafef56d))
* **deps:** update dependency opentofu to v1.13.2 ([#83](https://github.com/koreograf/koreograf/issues/83)) ([1c967dd](https://github.com/koreograf/koreograf/commit/1c967dd4a8545c176a9fc8e7b21bdc38b425bb0d))
* pull the published image in compose ([#91](https://github.com/koreograf/koreograf/issues/91)) ([65b76fd](https://github.com/koreograf/koreograf/commit/65b76fde2bae46e4104339090f95cb4d7f7d770e))
* use debian codenames in the demo role metadata ([#89](https://github.com/koreograf/koreograf/issues/89)) ([afd6ac1](https://github.com/koreograf/koreograf/commit/afd6ac16fdc7fccfe5aaf92323bc608281f0d834))

## [0.1.0-alpha.4](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.3...v0.1.0-alpha.4) (2026-10-23)


### Features

* schedule templates and workflows at a local time ([#66](https://github.com/koreograf/koreograf/issues/66)) ([7e9c955](https://github.com/koreograf/koreograf/commit/7e9c955943677452c883dc82b052e07b57f7ecac))


### Bug Fixes

* make netbox inventory group names ansible-safe ([#64](https://github.com/koreograf/koreograf/issues/64)) ([ab0a806](https://github.com/koreograf/koreograf/commit/ab0a8064177ffd38b82f37bca84a764e1a8096ad)), closes [#25](https://github.com/koreograf/koreograf/issues/25)
* set ansible_host for ipv6-only netbox devices ([#65](https://github.com/koreograf/koreograf/issues/65)) ([3ad2528](https://github.com/koreograf/koreograf/commit/3ad2528b2afcf9c0825bca4258b33fedc646c009)), closes [#48](https://github.com/koreograf/koreograf/issues/48)

## [0.1.0-alpha.3](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.2...v0.1.0-alpha.3) (2026-10-23)


### ⚠ BREAKING CHANGES

* Local jobs on the controller now default to administrators. An install that previously let operators, webhooks, or workflow nodes start those jobs sets `KOREOGRAF_LOCAL_RUNNER_FOR=all`. Every path project runs only when its directory is under an allowed root, including one an administrator saved. The examples directory is always allowed, so the seeded demo keeps running. Other directories go in `KOREOGRAF_PROJECT_ROOTS`. An empty LDAP service bind password fails sign-in with `ldap_is_not_fully_configured`.

### Bug Fixes

* close the five draft security advisories ([#53](https://github.com/koreograf/koreograf/issues/53)) ([6b29bdc](https://github.com/koreograf/koreograf/commit/6b29bdc6093af4371bdf4598790271890ea23e76))

## [0.1.0-alpha.2](https://github.com/koreograf/koreograf/compare/v0.1.0-alpha.1...v0.1.0-alpha.2) (2026-10-22)


### ⚠ BREAKING CHANGES

* error responses use a message key in error, plus optional vars, instead of a German sentence.

### Features

* let a template skip the git update on launch ([b22c75a](https://github.com/koreograf/koreograf/commit/b22c75ad7286128e4ac9529a4b1e1f0162c7438f))
* move visible copy into message catalogs ([3b2a6d0](https://github.com/koreograf/koreograf/commit/3b2a6d0f7fbbf78746c4c16a3a045c255e1a91a3))


### Bug Fixes

* forward log, database, and proxy settings in Compose ([#41](https://github.com/koreograf/koreograf/issues/41)) ([2995677](https://github.com/koreograf/koreograf/commit/29956778a99e06ecbea2e0c9e654ef68cadd6f47))
* keep demo role defaults when alert vars are missing ([#45](https://github.com/koreograf/koreograf/issues/45)) ([3c0fc3d](https://github.com/koreograf/koreograf/commit/3c0fc3df8876d176cf23159aac096c624efface8))
* return a catalog error when the JSON body is missing ([5e54e45](https://github.com/koreograf/koreograf/commit/5e54e45b09d03323916320fd2a2847721fb365c4)), closes [#30](https://github.com/koreograf/koreograf/issues/30)
* run local jobs from a relative data directory ([d229084](https://github.com/koreograf/koreograf/commit/d229084c0d2000fae085995efd78102d36918404)), closes [#36](https://github.com/koreograf/koreograf/issues/36) [#37](https://github.com/koreograf/koreograf/issues/37) [#17](https://github.com/koreograf/koreograf/issues/17)
* search LDAP groups with the service account ([#40](https://github.com/koreograf/koreograf/issues/40)) ([0d61ea1](https://github.com/koreograf/koreograf/commit/0d61ea19da5d72189980ef48c931028c563d4815)), closes [#20](https://github.com/koreograf/koreograf/issues/20) [#28](https://github.com/koreograf/koreograf/issues/28) [#51](https://github.com/koreograf/koreograf/issues/51)
* stop a canceled job by its process group ([#39](https://github.com/koreograf/koreograf/issues/39)) ([9197054](https://github.com/koreograf/koreograf/commit/9197054e385462454e66e9a6f068b42412cddd1f))

## 0.1.0-alpha.1

First public alpha. One Rust binary serves the API, the German UI, and the job runner. English is available from the language menu.

This release can run Ansible, OpenTofu, and shell jobs for teams in organizations. It stores credentials, inventories (including a project file and NetBox), and projects. Execution environments are global, per organization, or private to one team. The Galaxy, role, and OpenTofu cache stays under `data/cache/<team>/`. Workflows are directed graphs. Alertmanager and Grafana webhooks can start a job or a workflow. An administrator can set the directory, the HTTP proxy, the runner, and the job timeout, and can download or restore a backup of the SQLite file and `secret.key`. `GET /metrics` exposes Prometheus text.

Limits of this alpha: one SQLite file and one writer, so the Helm chart stays at one replica. There are no surveys, no schedules, no Receptor, and no high-availability setup. A `postgres://` URL stops startup. The container image is `linux/amd64`. The prototype expects a trusted network. The Docker socket is off unless you turn it on, and then it is root on the host.
