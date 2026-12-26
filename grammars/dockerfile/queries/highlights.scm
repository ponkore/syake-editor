; 文法のクレートの問い合わせより先に見る分（syake で色の付かない @property などを、色の付く名前にする）

(image_spec name: (image_name) @type)
(image_spec tag: (image_tag) @constant)
(image_spec digest: (image_digest) @constant)
(image_alias) @function

(arg_pair name: (unquoted_string) @attribute)
(env_pair name: (unquoted_string) @attribute)
(label_pair key: (_) @attribute)
(param) @attribute
(mount_param) @attribute
(expansion) @constant
